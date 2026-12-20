use crate::{
    context::ServerContext,
    events::HostEvents,
    session::{unauthorized, Session},
    stream::{StreamReader, StreamWriter},
};
use axome_client::{parse_id, Client, ClientError, MachineId};
use axome_protocol::{
    machines::{MachineRoute, MachineState, MachineStatus},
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
    let inventory = context.inventory.read();
    let remote = inventory
        .get(id)
        .and_then(|row| row.ok_or_else(|| "Unknown machine".to_owned()))
        .map_err(|message| WireError::HostUnavailable {
            host: id.to_owned(),
            message,
        })?;
    if let Some(upstream) = owner.upstreams.get(id) {
        return Ok(Destination::Machine(upstream.clone()));
    }
    let state = watch::channel(State::Connecting).0;
    let publisher = Publisher {
        id: id.to_owned(),
        state: state.clone(),
        events: owner.forwarded.clone(),
    };
    let task = tokio::spawn(maintain(
        context.clone(),
        key,
        remote.addresses.clone(),
        publisher,
    ));
    let upstream = Arc::new(Upstream {
        id: id.to_owned(),
        state,
        task,
    });
    owner.upstreams.insert(id.to_owned(), upstream.clone());
    Ok(Destination::Machine(upstream))
}

pub(crate) async fn close_removed(
    context: &ServerContext,
    retained: &std::collections::HashMap<String, usize>,
) {
    let sessions = context.routing_sessions.lock().clone();
    for session in sessions.into_iter().filter_map(|weak| weak.upgrade()) {
        let mut session = session.lock().await;
        let forwarded = session.forwarded.clone();
        session.upstreams.retain(|id, upstream| {
            if retained.contains_key(id) {
                return true;
            }
            // A list refresh can miss removal followed immediately by re-add.
            // Order loss with both the old and next dialer's status frames.
            upstream.close();
            if let Some(status) = upstream.status() {
                let _ = forwarded.send(Arc::new(status));
            }
            false
        });
    }
}

/// Pairing may restore access even when the address hints haven't changed.
pub(crate) async fn wake_machine(context: &ServerContext, id: &str) {
    let sessions = context.routing_sessions.lock().clone();
    for session in sessions.into_iter().filter_map(|weak| weak.upgrade()) {
        if let Some(upstream) = session.lock().await.upstreams.get(id) {
            if let State::Failed(_, wake) = &*upstream.state.borrow() {
                wake.notify_one();
            }
        }
    }
}

pub(crate) fn machine_hints(
    context: &ServerContext,
    key: MachineId,
) -> Result<Vec<String>, String> {
    context
        .inventory
        .read()
        .get(&key.to_string())?
        .map(|m| m.addresses.clone())
        .ok_or_else(|| "Unknown machine".to_owned())
}

pub(crate) async fn dial(
    context: &ServerContext,
    id: MachineId,
    hints: &[String],
) -> Result<Client, ClientError> {
    let network = context.network.get(context).await?;
    let addr = network.address_of(id, hints).await;
    if addr.addrs.is_empty() {
        return Err(ClientError::Transport(
            "No reachable address or relay".into(),
        ));
    }
    Client::connect(network.endpoint(), addr).await
}

enum State {
    Connecting,
    Ready(Arc<Client>, Option<MachineRoute>),
    // Keep the last failure visible through the retry. Each backoff gets its
    // own wakeup so concurrent requests share one dial.
    Failed(String, Arc<Notify>),
    Retired,
}

impl State {
    fn status(&self, id: &str) -> Option<EventFrame> {
        let (state, last_error, route) = match self {
            Self::Connecting => return None,
            Self::Ready(_, route) => (MachineState::Connected, None, *route),
            Self::Failed(message, _) => (MachineState::Unreachable, Some(message.clone()), None),
            Self::Retired => (MachineState::Idle, None, None),
        };
        Some(EventFrame::HostStatus {
            host: id.to_owned(),
            status: MachineStatus {
                state,
                last_error,
                route,
            },
        })
    }
}

fn retire(state: &watch::Sender<State>) {
    if let State::Ready(client, _) = state.send_replace(State::Retired) {
        client.close();
    }
}

/// The dial task's only writer. Closing a route and publishing an acknowledged
/// client (including its status) must be ordered even if abort hasn't run yet.
struct Publisher {
    id: String,
    state: watch::Sender<State>,
    events: HostEvents,
}

impl Publisher {
    fn publish(&self, next: State) -> bool {
        self.state.send_if_modified(|current| {
            if matches!(current, State::Retired) {
                return false;
            }
            *current = next;
            if let Some(status) = current.status(&self.id) {
                let _ = self.events.send(Arc::new(status));
            }
            true
        })
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        // Upstream holds a sender too, so a stopped dialer must wake its waiters.
        retire(&self.state);
    }
}

pub(crate) struct Upstream {
    id: String,
    state: watch::Sender<State>,
    task: JoinHandle<()>,
}

impl Upstream {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The status last reported on the events stream, as a frame to send again.
    pub(crate) fn status(&self) -> Option<EventFrame> {
        self.state.borrow().status(&self.id)
    }

    pub(crate) fn close(&self) {
        retire(&self.state);
        self.task.abort();
    }

    fn unavailable(&self, message: impl ToString) -> WireError {
        WireError::HostUnavailable {
            host: self.id.clone(),
            message: message.to_string(),
        }
    }

    async fn client(&self) -> Result<Arc<Client>, WireError> {
        let mut state = self.state.subscribe();
        let mut first = true;
        loop {
            match &*state.borrow_and_update() {
                State::Ready(client, _) => return Ok(client.clone()),
                State::Retired => return Err(self.unavailable("Machine disconnected")),
                State::Failed(_, wake) if first => wake.notify_one(),
                State::Failed(message, _) => return Err(self.unavailable(message)),
                State::Connecting => {}
            }
            first = false;
            state
                .changed()
                .await
                .map_err(|_| self.unavailable("Machine disconnected"))?;
        }
    }

    pub(crate) async fn call(&self, request: &Request) -> Response {
        self.client()
            .await?
            .call(None, request)
            .await
            .map_err(|error| match error {
                ClientError::Wire(error) => error,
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
    mut hints: Vec<String>,
    publisher: Publisher,
) {
    let mut delay = 1;
    loop {
        let message = match dial(&context, key, &hints).await {
            Ok(client) => {
                let client = Arc::new(client);
                let result = publisher.forward(&client, &mut delay).await;
                client.close();
                match result {
                    Ok(()) => return,
                    Err(error) => error.to_string(),
                }
            }
            Err(error) => error.to_string(),
        };
        let wake = Arc::new(Notify::new());
        if !publisher.publish(State::Failed(message, wake.clone())) {
            return;
        }
        tokio::select! {
            _ = wake.notified() => delay = 1,
            _ = backoff(&mut delay) => {},
        }
        let Ok(next) = machine_hints(&context, key) else {
            return;
        };
        hints = next;
    }
}

impl Publisher {
    async fn forward(&self, client: &Arc<Client>, delay: &mut u64) -> Result<(), ClientError> {
        let stream = client.events().await?;
        tokio::pin!(stream);
        let mut route = client.route();
        *delay = 1;
        while self.publish(State::Ready(client.clone(), route)) {
            loop {
                tokio::select! {
                    event = stream.next() => {
                        let frame = event.ok_or_else(|| ClientError::Transport("Events stream closed".into()))??;
                        if let Some(frame) = relayed(&self.id, frame) {
                            let _ = self.events.send(Arc::new(frame));
                        }
                    }
                    _ = client.route_changed() => {
                        let next = client.route();
                        if next != route {
                            route = next;
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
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
        EventFrame::Host { host: Some(_), .. } | EventFrame::HostStatus { .. } => None,
    }
}

#[cfg(test)]
impl Upstream {
    pub(crate) fn failed(id: &str, message: &str) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            state: watch::channel(State::Failed(message.into(), Arc::new(Notify::new()))).0,
            task: tokio::spawn(std::future::pending()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::rpc::HostEventWire;

    #[tokio::test]
    async fn retirement_wakes_waiters_and_rejects_late_publication() {
        let upstream = Upstream::failed("peer", "offline");
        let dialer = Publisher {
            id: upstream.id.clone(),
            state: upstream.state.clone(),
            events: tokio::sync::broadcast::channel(1).0,
        };
        let mut waiting = Box::pin(upstream.client());
        assert!(crate::test_future::pending(&mut waiting).await);
        upstream.close();
        assert!(!dialer.publish(State::Failed("late".into(), Arc::new(Notify::new()))));
        assert!(matches!(
            waiting.await,
            Err(WireError::HostUnavailable { .. })
        ));
    }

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
