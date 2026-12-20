use crate::{
    dispatch::ServerContext,
    events::HostEvents,
    session::{unauthorized, Session},
    stream::{StreamReader, StreamWriter},
};
use axome_client::{parse_id, MachineId, RemoteClient, RemoteError};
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
    if !owner.can_route() {
        return Err(unauthorized("this client cannot reach other machines"));
    }
    if let Some(upstream) = owner.upstreams.get(id) {
        return Ok(Destination::Machine(upstream.clone()));
    }
    let key = parse_id(id).map_err(|error| WireError::InvalidArgument {
        message: error.to_string(),
    })?;
    // Register before looking up the hints: concurrent removal either changes
    // what we read or waits for this session lock and closes what we publish.
    if owner.upstreams.is_empty() {
        let weak = Arc::downgrade(session);
        let mut sessions = context.routing_sessions.lock();
        sessions.retain(|other| other.strong_count() > 0 && !other.ptr_eq(&weak));
        sessions.push(weak);
    }
    let hints =
        machine_hints(context, key)
            .await
            .map_err(|message| WireError::HostUnavailable {
                host: id.to_owned(),
                message,
            })?;
    let (tx, state) = watch::channel(None);
    let (reported, status) = watch::channel(None);
    let task = tokio::spawn(maintain(
        context.clone(),
        key,
        hints,
        owner.forwarded.clone(),
        tx,
        reported,
    ));
    let upstream = Arc::new(Upstream {
        id: id.to_owned(),
        state,
        status,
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

pub(crate) async fn machine_hints(
    context: &ServerContext,
    key: MachineId,
) -> Result<Vec<String>, String> {
    let dirs = context.dirs.clone();
    let id = key.to_string();
    tokio::task::spawn_blocking(move || {
        resolve_effective_settings_for_folder_path(&dirs, None)
            .settings
            .machines
            .into_values()
            .find(|remote| remote.id == id)
            .map(|remote| remote.addresses)
            .or_else(|| {
                crate::membership::machines(&dirs.data)
                    .ok()?
                    .into_iter()
                    .find(|machine| machine.id == id)
                    .map(|machine| machine.addresses)
            })
            .ok_or_else(|| "Unknown machine".to_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(crate) async fn dial(
    context: &ServerContext,
    id: MachineId,
    hints: &[String],
) -> Result<RemoteClient, RemoteError> {
    let network = context.network.get(context).await?;
    let addr = network.address_of(id, hints).await;
    if addr.addrs.is_empty() {
        return Err(RemoteError::Transport(
            "No reachable address or relay".into(),
        ));
    }
    RemoteClient::connect(network.endpoint(), addr).await
}

// None while dialing. Each backoff gets a fresh wakeup, so concurrent
// requests share one retry and cannot accidentally skip the next backoff.
type State = Option<Result<Arc<RemoteClient>, (String, Arc<Notify>)>>;

pub(crate) struct Upstream {
    id: String,
    state: watch::Receiver<State>,
    /// The last `HostStatus` sent for this machine; none before the first dial ends.
    status: watch::Receiver<Option<MachineStatus>>,
    task: JoinHandle<()>,
}

impl Upstream {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The status last reported on the events stream, as a frame to send again.
    pub(crate) fn status(&self) -> Option<EventFrame> {
        let status = self.status.borrow().clone()?;
        Some(EventFrame::HostStatus {
            host: self.id.clone(),
            status,
        })
    }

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

    pub(crate) async fn open(&self, open: Open) -> Result<(StreamWriter, StreamReader), WireError> {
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
                Err(error) => writer.refuse(error).await,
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
    key: MachineId,
    hints: Vec<String>,
    events: HostEvents,
    state: watch::Sender<State>,
    reported: watch::Sender<Option<MachineStatus>>,
) {
    let id = key.to_string();
    // Record before sending, so a `Resync` never repeats an older status.
    let status = |state, last_error, route| {
        let status = MachineStatus {
            state,
            last_error,
            route,
        };
        reported.send_replace(Some(status.clone()));
        let _ = events.send(Arc::new(EventFrame::HostStatus {
            host: id.clone(),
            status,
        }));
    };
    let mut hints = Ok(hints);
    let mut delay = 1;
    loop {
        let connected = match hints {
            Ok(hints) => dial(&context, key, &hints)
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
                        let mut route = client.route();
                        status(MachineState::Connected, None, route);
                        delay = 1;
                        loop {
                            let event = tokio::select! {
                                event = stream.next() => event,
                                _ = client.route_changed() => {
                                    let next = client.route();
                                    if next != route {
                                        route = next;
                                        status(MachineState::Connected, None, route);
                                    }
                                    continue;
                                }
                            };
                            match event {
                                Some(Ok(frame)) => {
                                    if let Some(frame) = relayed(&id, frame) {
                                        let _ = events.send(Arc::new(frame));
                                    }
                                }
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
        status(MachineState::Unreachable, Some(message), None);
        tokio::select! {
            _ = wake.notified() => delay = 1,
            _ = backoff(&mut delay) => {},
        }
        state.send_replace(None);
        hints = machine_hints(&context, key).await;
    }
}

/// What this session sees of a frame from another machine's events stream:
/// its own events, attributed to it, and its `Resync`, since a loss there is
/// a loss here. Its statuses and shutdown notice describe its own upstreams
/// and clients, not this session.
fn relayed(id: &str, frame: EventFrame) -> Option<EventFrame> {
    match frame {
        EventFrame::Host { host: None, event } => Some(EventFrame::Host {
            host: Some(id.to_owned()),
            event,
        }),
        EventFrame::Resync => Some(EventFrame::Resync),
        EventFrame::Host { host: Some(_), .. }
        | EventFrame::HostStatus { .. } => None,
    }
}

#[cfg(test)]
impl Upstream {
    /// An upstream whose task never runs, holding `status` as last reported.
    pub(crate) fn reported(id: &str, status: Option<MachineStatus>) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            state: watch::channel(None).1,
            status: watch::channel(status).1,
            task: tokio::spawn(std::future::pending()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::rpc::HostEventWire;

    #[test]
    fn an_upstream_resync_reaches_this_session() {
        assert!(matches!(
            relayed("b", EventFrame::Resync),
            Some(EventFrame::Resync)
        ));
        assert!(matches!(
            relayed("b", EventFrame::Host { host: None, event: HostEventWire::ChatsChanged(()) }),
            Some(EventFrame::Host { host: Some(host), .. }) if host == "b"
        ));
    }
}
