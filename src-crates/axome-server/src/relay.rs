use crate::{
    dispatch::ServerContext,
    events::HostEvents,
    session::{unauthorized, Session},
    stream::{StreamReader, StreamWriter},
};
use axome_client::{client::client_endpoint, Fingerprint, RemoteClient, RemoteError};
use axome_core::services::settings_resolution::resolve_effective_settings_for_folder_path;
use axome_protocol::{
    machines::{MachineState, MachineStatus},
    rpc::{EventFrame, Open, Request, Response, WireError},
};
use futures_util::StreamExt;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{watch, Mutex, Notify},
    task::JoinHandle,
};

pub(crate) enum Destination {
    Here,
    Machine(Arc<Upstream>),
}

pub(crate) fn routed_events_error() -> WireError {
    WireError::InvalidArgument {
        message: "Events are forwarded on this connection's events stream".into(),
    }
}

pub(crate) async fn destination(
    context: &Arc<ServerContext>,
    session: &Arc<Mutex<Session>>,
    host: Option<&str>,
) -> Result<Destination, WireError> {
    let Some(id) = host.filter(|id| *id != context.config.machine_id) else {
        return Ok(Destination::Here);
    };
    let mut owner = session.lock().await;
    if !owner.can_route {
        return Err(unauthorized("this client cannot reach other machines"));
    }
    if let Some(upstream) = owner.upstreams.get(id) {
        return Ok(Destination::Machine(upstream.clone()));
    }
    let fingerprint = Fingerprint::from_id(id).map_err(|error| WireError::InvalidArgument {
        message: error.to_string(),
    })?;
    // Register before looking up the pin: concurrent removal either changes
    // what we read or waits for this session lock and closes what we publish.
    if owner.upstreams.is_empty() {
        let weak = Arc::downgrade(session);
        let mut sessions = context.routing_sessions.lock();
        sessions.retain(|other| other.strong_count() > 0 && !other.ptr_eq(&weak));
        sessions.push(weak);
    }
    let address = machine_address(context, fingerprint)
        .await
        .map_err(|message| WireError::HostUnavailable {
            host: id.to_owned(),
            message,
        })?;
    let (tx, state) = watch::channel(None);
    let task = tokio::spawn(maintain(
        context.clone(),
        fingerprint,
        address,
        owner.forwarded.clone(),
        tx,
    ));
    let upstream = Arc::new(Upstream {
        id: id.to_owned(),
        state,
        task,
    });
    owner.upstreams.insert(id.to_owned(), upstream.clone());
    Ok(Destination::Machine(upstream))
}

pub(crate) async fn close_machine(context: &ServerContext, id: &str) {
    let sessions = context.routing_sessions.lock().clone();
    for session in sessions.into_iter().filter_map(|weak| weak.upgrade()) {
        if let Some(upstream) = session.lock().await.upstreams.remove(id) {
            upstream.close();
        }
    }
}

pub(crate) async fn machine_address(
    context: &ServerContext,
    fingerprint: Fingerprint,
) -> Result<String, String> {
    let dirs = context.dirs.clone();
    tokio::task::spawn_blocking(move || {
        resolve_effective_settings_for_folder_path(&dirs, None)
            .settings
            .remotes
            .into_values()
            .find(|remote| remote.fingerprint.parse().ok() == Some(fingerprint))
            .map(|remote| remote.address)
            .or_else(|| {
                crate::membership::machines(&dirs.data)
                    .ok()?
                    .into_iter()
                    .find(|machine| machine.id == fingerprint.id())
                    .map(|machine| machine.address)
            })
            .ok_or_else(|| "Unknown machine".to_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(crate) async fn dial(
    context: &ServerContext,
    address: &str,
    fingerprint: Fingerprint,
) -> Result<RemoteClient, RemoteError> {
    RemoteClient::connect_host(
        context.client_endpoint.get_or_init(client_endpoint),
        address,
        context.identity.clone(),
        fingerprint,
    )
    .await
}

// None while dialing. Each backoff gets a fresh wakeup, so concurrent
// requests share one retry and cannot accidentally skip the next backoff.
type State = Option<Result<Arc<RemoteClient>, (String, Arc<Notify>)>>;

pub(crate) struct Upstream {
    id: String,
    state: watch::Receiver<State>,
    task: JoinHandle<()>,
}

impl Upstream {
    pub(crate) fn close(&self) {
        self.task.abort();
        if let Some(Ok(client)) = &*self.state.borrow() {
            client.close();
        }
    }

    fn unavailable(&self, message: impl ToString) -> WireError {
        WireError::HostUnavailable {
            host: self.id.clone(),
            message: message.to_string(),
        }
    }

    async fn client(&self) -> Result<Arc<RemoteClient>, WireError> {
        let mut state = self.state.clone();
        let retry = match &*state.borrow_and_update() {
            Some(Err((_, wake))) => Some(wake.clone()),
            _ => None,
        };
        if let Some(wake) = retry {
            wake.notify_one();
            state
                .changed()
                .await
                .map_err(|_| self.unavailable("Machine disconnected"))?;
        }
        let ready = state
            .wait_for(Option::is_some)
            .await
            .map_err(|_| self.unavailable("Machine disconnected"))?;
        ready
            .as_ref()
            .unwrap()
            .clone()
            .map_err(|(message, _)| self.unavailable(message))
    }

    pub(crate) async fn call(&self, request: &Request) -> Response {
        self.client()
            .await?
            .call(None, request)
            .await
            .map_err(|error| match error {
                RemoteError::Wire(error) => error,
                error => self.unavailable(error),
            })
    }

    async fn open(&self, open: Open) -> Result<(StreamWriter, StreamReader), WireError> {
        let client = self.client().await?;
        let (send, recv) = client
            .open_stream(None, open)
            .await
            .map_err(|error| self.unavailable(error))?;
        Ok((
            StreamWriter::quic(send, client.connection().clone()),
            StreamReader::quic(recv),
        ))
    }

    pub(crate) async fn stream(
        &self,
        open: Open,
        mut writer: StreamWriter,
        reader: StreamReader,
        mut stop: watch::Receiver<bool>,
    ) {
        let forward = async {
            let opened = tokio::select! {
                _ = writer.stopped() => return,
                opened = self.open(open) => opened,
            };
            match opened {
                Ok((send, recv)) if reader.is_web() => {
                    // A WebSocket close ends both directions. Keep reading for
                    // closure even when the upstream no longer wants input.
                    let down = copy(recv, writer);
                    tokio::pin!(down);
                    tokio::select! {
                        _ = copy(reader, send) => down.await,
                        _ = &mut down => {},
                    }
                }
                Ok((send, recv)) => {
                    tokio::join!(copy(reader, send), copy(recv, writer));
                }
                Err(error) => {
                    let _ = writer.write_json(&Response::Err(error)).await;
                    let _ = writer.finish().await;
                }
            }
        };
        tokio::select! {
            _ = stop.wait_for(|closed| *closed) => {},
            _ = forward => {},
        }
    }
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.close();
    }
}

async fn copy(mut reader: StreamReader, mut writer: StreamWriter) {
    loop {
        let frame = tokio::select! {
            _ = writer.stopped() => {
                // Drop QUIC readers to send STOP_SENDING; a WebSocket has no half-close.
                if reader.is_web() { let _ = reader.observe_close().await; }
                return;
            }
            frame = reader.read_tagged_bytes() => frame,
        };
        match frame {
            Ok(Some((tag, bytes))) => {
                if writer.write_tagged_bytes(tag, &bytes).await.is_err() {
                    break;
                }
            }
            Ok(None) => {
                let _ = writer.finish().await;
                return;
            }
            Err(_) => break,
        }
    }
    writer.reset().await;
}

pub(crate) async fn backoff(delay: &mut u64) {
    tokio::time::sleep(Duration::from_secs(*delay)).await;
    *delay = (*delay * 2).min(30);
}

async fn maintain(
    context: Arc<ServerContext>,
    fingerprint: Fingerprint,
    address: String,
    events: HostEvents,
    state: watch::Sender<State>,
) {
    let id = fingerprint.id();
    let status = |state, last_error| {
        let _ = events.send(Arc::new(EventFrame::HostStatus {
            host: id.clone(),
            status: MachineStatus { state, last_error },
        }));
    };
    let mut address = Ok(address);
    let mut delay = 1;
    loop {
        let connected = match address {
            Ok(address) => dial(&context, &address, fingerprint)
                .await
                .map_err(|error| error.to_string()),
            Err(message) => Err(message),
        };
        let message = match connected {
            Ok(client) => {
                let client = Arc::new(client);
                let message = match client.events().await {
                    Ok(stream) => {
                        tokio::pin!(stream);
                        state.send_replace(Some(Ok(client.clone())));
                        status(MachineState::Connected, None);
                        delay = 1;
                        loop {
                            match stream.next().await {
                                Some(Ok(EventFrame::Host { host: None, event })) => {
                                    let _ = events.send(Arc::new(EventFrame::Host {
                                        host: Some(id.clone()),
                                        event,
                                    }));
                                }
                                Some(Ok(_)) => continue,
                                Some(Err(error)) => break error.to_string(),
                                None => break "Events stream closed".to_owned(),
                            }
                        }
                    }
                    Err(error) => error.to_string(),
                };
                client.close();
                message
            }
            Err(message) => message,
        };
        let wake = Arc::new(Notify::new());
        state.send_replace(Some(Err((message.clone(), wake.clone()))));
        status(MachineState::Unreachable, Some(message));
        tokio::select! {
            _ = wake.notified() => delay = 1,
            _ = backoff(&mut delay) => {},
        }
        state.send_replace(None);
        address = machine_address(&context, fingerprint).await;
    }
}
