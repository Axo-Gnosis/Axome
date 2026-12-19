use crate::{
    dispatch, events,
    open::serve_open,
    relay::{self, Destination},
    session::{cleanup_session, unauthorized, Session},
    stream::{StreamReader, StreamWriter},
};
use axome_core::Host;
use axome_protocol::rpc::{
    EventFrame, Open, Request, Response as RpcResponse, Routed, MAX_FRAME_BYTES,
    MAX_REQUEST_FRAME_BYTES, MAX_STREAMS_PER_CONNECTION,
};
use axum::{
    extract::{
        ws::{close_code, CloseFrame, Message, WebSocket, WebSocketUpgrade},
        Query, State,
    },
    http::{header, uri::Authority, HeaderMap, HeaderValue, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    future::{Future, IntoFuture},
    net::IpAddr,
    path::PathBuf,
    str::FromStr,
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc, Mutex as StdMutex,
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc, watch, Mutex, OwnedSemaphorePermit, Semaphore},
    time::{interval_at, timeout, Instant, MissedTickBehavior},
};
use tokio_util::task::TaskTracker;
use tower_http::{
    services::{fs::ServeFileSystemResponseBody, ServeDir, ServeFile},
    set_header::SetResponseHeader,
};

const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// How a web control socket checks that its client is still there.
#[derive(Clone, Copy, Debug)]
pub struct WebHeartbeat {
    /// Time between pings.
    pub interval: Duration,
    /// How long an unanswered ping may stand before the socket is closed.
    pub pong_deadline: Duration,
}

impl Default for WebHeartbeat {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(10),
            pong_deadline: IO_TIMEOUT,
        }
    }
}

#[derive(Clone)]
pub(crate) struct WebState {
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    connections: Arc<Semaphore>,
    requests: Arc<Semaphore>,
    controls: Arc<StdMutex<HashMap<String, Arc<Control>>>>,
    upgrades: TaskTracker,
    /// Wakes pending hellos. Admission checks and updates hold the controls lock.
    closing: Arc<watch::Sender<bool>>,
    allowed_origins: Arc<[Origin]>,
    heartbeat: WebHeartbeat,
}

/// `(scheme, host, port)` of an `http(s)://host[:port]` origin.
pub(crate) type Origin = (String, String, u16);

/// A web control socket and the requests and streams admitted under its ID.
struct Control {
    session: Arc<Mutex<Session>>,
    budget: Arc<Semaphore>,
    live_ids: StdMutex<HashSet<u64>>,
    close_code: AtomicU16,
    tasks: TaskTracker,
    stop: watch::Sender<bool>,
    retired: parking_lot::Mutex<bool>,
}

impl Control {
    fn new() -> Arc<Self> {
        let mut session = Session::new(None, true, false);
        session.can_route = true;
        Arc::new(Self {
            session: Arc::new(Mutex::new(session)),
            budget: Arc::new(Semaphore::new(MAX_STREAMS_PER_CONNECTION as usize)),
            live_ids: StdMutex::new(HashSet::new()),
            close_code: AtomicU16::new(close_code::NORMAL),
            tasks: TaskTracker::new(),
            stop: watch::channel(false).0,
            retired: parking_lot::Mutex::new(false),
        })
    }

    fn retire(&self) {
        *self.retired.lock() = true;
        self.tasks.close();
        self.stop.send_replace(true);
    }

    fn admitted(&self) -> bool {
        !*self.retired.lock()
    }

    fn admit<T>(&self, track: impl FnOnce(&TaskTracker) -> T) -> Option<T> {
        // Closing the tracker doesn't prevent new tokens. Hold the retirement
        // lock through tracking so teardown cannot miss an admitted task.
        let retired = self.retired.lock();
        (!*retired).then(|| track(&self.tasks))
    }

    async fn drained(&self) {
        self.tasks.wait().await;
    }
}

struct Outgoing {
    message: Message,
    id: Option<u64>,
    _admission: Option<OwnedSemaphorePermit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Incoming {
    id: Option<u64>,
    host: Option<String>,
    request: Option<Request>,
    pong: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HelloEnvelope {
    hello: Hello,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {}

#[derive(Serialize)]
struct Ready<'a> {
    ready: ReadyId<'a>,
}

#[derive(Serialize)]
struct ReadyId<'a> {
    connection_id: &'a str,
}

#[derive(Serialize)]
struct ReplyEnvelope<'a> {
    id: u64,
    response: &'a RpcResponse,
}

#[derive(Serialize)]
struct EventEnvelope<'a> {
    event: &'a EventFrame,
}

impl WebState {
    pub(crate) fn new(
        host: Arc<Host>,
        context: Arc<dispatch::ServerContext>,
        connections: Arc<Semaphore>,
        requests: Arc<Semaphore>,
        allowed_origins: Vec<Origin>,
        heartbeat: WebHeartbeat,
    ) -> Self {
        Self {
            host,
            context,
            connections,
            requests,
            controls: Arc::new(StdMutex::new(HashMap::new())),
            upgrades: TaskTracker::new(),
            closing: Arc::new(watch::channel(false).0),
            allowed_origins: allowed_origins.into(),
            heartbeat,
        }
    }

    fn stop_all(&self) {
        let controls = self.controls.lock().expect("web controls poisoned");
        self.closing.send_replace(true);
        for control in controls.values() {
            control.retire();
        }
    }
}

/// Nix store files all carry the epoch as their mtime, so honoring
/// `If-Modified-Since` answers 304 for every new build and the browser keeps
/// its old shell and chunks.
async fn forget_modified_since(mut request: axum::extract::Request) -> axum::extract::Request {
    request.headers_mut().remove(header::IF_MODIFIED_SINCE);
    request
}

pub(crate) async fn run(
    listener: TcpListener,
    assets: PathBuf,
    state: WebState,
    stop: watch::Sender<bool>,
    mut shutdown: watch::Receiver<bool>,
) {
    let routes = Router::new()
        .route("/ws", get(control_upgrade))
        .route("/ws/stream", get(stream_upgrade))
        // Content-hashed build output never changes under one name. A missing
        // chunk is a 404, never the shell, so a stale tab fails loudly; it is
        // also never cached, so the chunk is found once a matching build lands.
        .nest_service(
            "/_app/immutable",
            SetResponseHeader::overriding(
                ServeDir::new(assets.join("_app/immutable")),
                header::CACHE_CONTROL,
                |response: &Response<ServeFileSystemResponseBody>| {
                    let status = response.status();
                    let found = status.is_success() || status == StatusCode::NOT_MODIFIED;
                    Some(HeaderValue::from_static(if found {
                        "public, max-age=31536000, immutable"
                    } else {
                        "no-store"
                    }))
                },
            ),
        )
        // Refetch the shell on every load: one from an older build speaks a
        // stale wire protocol.
        .fallback_service(
            Router::new()
                .fallback_service(SetResponseHeader::overriding(
                    ServeDir::new(&assets).fallback(ServeFile::new(assets.join("index.html"))),
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("no-cache"),
                ))
                .layer(middleware::map_request(forget_modified_since)),
        )
        .layer(middleware::from_fn_with_state(
            state.allowed_origins.clone(),
            check_host,
        ))
        .with_state(state.clone());
    let server = axum::serve(listener, routes)
        .with_graceful_shutdown({
            let mut shutdown = shutdown.clone();
            async move {
                let _ = shutdown.changed().await;
            }
        })
        .into_future();
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => {
            if let Err(error) = result { tracing::error!(%error, "web listener exited"); }
            let _ = stop.send(true);
        },
        _ = shutdown.changed() => {
            state.stop_all();
            if let Err(error) = server.await { tracing::error!(%error, "web listener shutdown failed"); }
        }
    }
    state.stop_all();
    state.upgrades.close();
    state.upgrades.wait().await;
}

fn authority(value: &str, scheme: &str) -> Option<(String, u16)> {
    let parsed = Authority::from_str(value).ok()?;
    let host = parsed.host();
    if value.contains('@') || host.is_empty() {
        return None;
    }
    let port = match value.strip_prefix(host)? {
        "" if scheme == "https" => 443,
        "" => 80,
        explicit => explicit.strip_prefix(':')?.parse::<u16>().ok()?,
    };
    Some((host.to_ascii_lowercase(), port))
}

pub(crate) fn parse_origin(value: &str) -> Option<Origin> {
    let (scheme, raw_authority) = value.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https")
        || raw_authority
            .chars()
            .any(|ch| matches!(ch, '/' | '?' | '#' | '\\'))
    {
        return None;
    }
    let (host, port) = authority(raw_authority, &scheme)?;
    Some((scheme, host, port))
}

// Check every route before the WebSocket origin rules: matching Origin and Host
// alone does not rule out DNS rebinding.
async fn check_host(
    State(allowed): State<Arc<[Origin]>>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let Some((host, _)) = hosts
        .next()
        .and_then(|value| authority(value.to_str().ok()?, "http"))
    else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let ip = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&host);
    let trusted = host == "localhost"
        || ip.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        || allowed.iter().any(|(_, name, _)| name == &host);
    if hosts.next().is_some() || !trusted {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

/// The page's own origin, or one `web.allowedOrigins` trusts.
fn trusted_origin(headers: &HeaderMap, allowed: &[Origin]) -> bool {
    if headers.get_all(header::ORIGIN).iter().count() != 1 {
        return false;
    }
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_origin)
    else {
        return false;
    };
    if allowed.contains(&origin) {
        return true;
    }
    let (scheme, host, port) = origin;
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| authority(value, &scheme))
        == Some((host, port))
}

fn upgrade_limits(ws: WebSocketUpgrade) -> WebSocketUpgrade {
    ws.max_message_size(MAX_FRAME_BYTES + 1)
        .max_frame_size(MAX_FRAME_BYTES + 1)
}

async fn control_upgrade(
    State(state): State<WebState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !trusted_origin(&headers, &state.allowed_origins) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (permit, token) = {
        let _controls = state.controls.lock().expect("web controls poisoned");
        if *state.closing.borrow() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let Ok(permit) = Arc::clone(&state.connections).try_acquire_owned() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        (permit, state.upgrades.token())
    };
    upgrade_limits(ws)
        .on_upgrade(move |socket| async move {
            let _tracking = token;
            let _admission = permit;
            control_socket(socket, state).await;
        })
        .into_response()
}

async fn stream_upgrade(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    ws: WebSocketUpgrade,
) -> Response {
    if !trusted_origin(&headers, &state.allowed_origins) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(id) = query.get("connection_id") else {
        return StatusCode::FORBIDDEN.into_response();
    };
    // Admission and retirement share the control's authority lock: teardown
    // cannot miss a late upgrade, and retired controls get 403.
    let (control, permit, token) = {
        let controls = state.controls.lock().expect("web controls poisoned");
        if *state.closing.borrow() {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Some(control) = controls.get(id).cloned() else {
            return StatusCode::FORBIDDEN.into_response();
        };
        let admitted = control.admit(|tasks| {
            if *control.stop.borrow() {
                return Err(StatusCode::FORBIDDEN);
            }
            let permit = Arc::clone(&control.budget)
                .try_acquire_owned()
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            Ok((permit, tasks.token()))
        });
        match admitted {
            Some(Ok((permit, token))) => (control, permit, token),
            Some(Err(status)) => return status.into_response(),
            None => return StatusCode::FORBIDDEN.into_response(),
        }
    };
    upgrade_limits(ws)
        .on_upgrade(move |socket| async move {
            let _tracking = token;
            let _admission = permit;
            stream_socket(socket, state, control).await;
        })
        .into_response()
}

fn close(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }))
}

/// The first application frame must be a strict text hello. Ping/Pong may
/// precede it; anything else closes with policy, oversize with 1009.
async fn read_hello(
    stream: &mut futures_util::stream::SplitStream<WebSocket>,
    mut closing: watch::Receiver<bool>,
) -> Result<Hello, u16> {
    let first = tokio::select! {
        _ = closing.wait_for(|closing| *closing) => return Err(close_code::AWAY),
        result = timeout(IO_TIMEOUT, async {
            loop {
                match stream.next().await {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    message => break message,
                }
            }
        }) => result,
    };
    let text = match first {
        Ok(Some(Ok(Message::Text(text)))) => text,
        Ok(Some(Err(_))) => return Err(close_code::SIZE),
        _ => return Err(close_code::POLICY),
    };
    if text.len() > MAX_REQUEST_FRAME_BYTES {
        return Err(close_code::SIZE);
    }
    serde_json::from_str::<HelloEnvelope>(&text)
        .map(|envelope| envelope.hello)
        .map_err(|_| close_code::POLICY)
}

async fn control_socket(socket: WebSocket, state: WebState) {
    let (mut sink, mut stream) = socket.split();
    if let Err(code) = read_hello(&mut stream, state.closing.subscribe()).await {
        let _ = timeout(IO_TIMEOUT, sink.send(close(code, "invalid hello"))).await;
        return;
    }
    let control = Control::new();
    let id = uuid::Uuid::new_v4().to_string();
    {
        let mut controls = state.controls.lock().expect("web controls poisoned");
        if *state.closing.borrow() {
            control.retire();
        } else {
            controls.insert(id.clone(), Arc::clone(&control));
        }
    }
    let events = state.context.host_events.subscribe();
    let ready = serde_json::to_string(&Ready {
        ready: ReadyId { connection_id: &id },
    })
    .expect("ready is serializable");
    let mut stop_rx = control.stop.subscribe();
    let ready_sent = if *stop_rx.borrow() {
        false
    } else {
        tokio::select! {
            _ = stop_rx.changed() => false,
            result = timeout(IO_TIMEOUT, sink.send(Message::Text(ready.into()))) => matches!(result, Ok(Ok(()))),
        }
    };
    let writer = if ready_sent {
        let (tx, rx) = mpsc::channel(16);
        let writer_control = Arc::clone(&control);
        let writer = tokio::spawn(async move {
            write_control(sink, rx, writer_control, stop_rx).await;
        });
        let code = read_control(stream, events, tx, &state, &control).await;
        if code != close_code::NORMAL {
            control.close_code.store(code, Ordering::Relaxed);
        }
        Some(writer)
    } else {
        None
    };
    // Fence admission and close stream lookup before draining tracked work.
    control.retire();
    state
        .controls
        .lock()
        .expect("web controls poisoned")
        .remove(&id);
    control.drained().await;
    if let Err(error) = cleanup_session(&state.host, &state.context.folders, &control.session).await
    {
        tracing::error!(?error, "web connection cleanup failed");
    }
    if let Some(writer) = writer {
        if let Err(error) = writer.await {
            tracing::warn!(%error, "web writer task failed");
        }
    }
}

async fn write_control(
    mut sink: futures_util::stream::SplitSink<WebSocket, Message>,
    mut rx: mpsc::Receiver<Outgoing>,
    control: Arc<Control>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            break;
        }
        let outgoing = tokio::select! {
            biased;
            _ = stop.changed() => break,
            outgoing = rx.recv() => outgoing,
        };
        let Some(outgoing) = outgoing else { break };
        // Free the id before its reply becomes observable: a client may reuse an
        // answered id at once. A still-executing duplicate stays refused, and the
        // single FIFO writer keeps a reused id's reply behind this one.
        if let Some(id) = outgoing.id {
            control
                .live_ids
                .lock()
                .expect("request IDs poisoned")
                .remove(&id);
        }
        let result = tokio::select! {
            biased;
            _ = stop.changed() => break,
            result = timeout(IO_TIMEOUT, sink.send(outgoing.message)) => result,
        };
        if !matches!(result, Ok(Ok(()))) {
            break;
        }
    }
    control.stop.send_replace(true);
    drop(rx);
    let code = control.close_code.load(Ordering::Relaxed);
    let _ = timeout(IO_TIMEOUT, sink.send(close(code, "closing"))).await;
}

/// Wait for the shared execution permit, then re-check authority: a request
/// retired while queued never enters dispatch. A dispatched request runs to
/// completion so its owned effects are never abandoned mid-flight.
async fn execute(
    control: &Control,
    requests: Arc<Semaphore>,
    request: impl Future<Output = RpcResponse>,
) -> Option<RpcResponse> {
    let _execution = requests.acquire_owned().await.ok()?;
    if !control.admitted() {
        return Some(Err(unauthorized("Connection was retired")));
    }
    Some(request.await)
}

async fn read_control(
    mut stream: futures_util::stream::SplitStream<WebSocket>,
    mut events: broadcast::Receiver<Arc<EventFrame>>,
    tx: mpsc::Sender<Outgoing>,
    state: &WebState,
    control: &Arc<Control>,
) -> u16 {
    let mut forwarded = control.session.lock().await.forwarded.subscribe();
    let mut stop = control.stop.subscribe();
    if *stop.borrow() {
        return close_code::NORMAL;
    }
    let WebHeartbeat {
        interval,
        pong_deadline,
    } = state.heartbeat;
    let mut heartbeat = interval_at(Instant::now() + interval, interval);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut sequence = 0_u32;
    let mut awaiting_pong = None;
    let expiry = tokio::time::sleep(pong_deadline);
    tokio::pin!(expiry);
    loop {
        tokio::select! {
            _ = stop.changed() => break close_code::NORMAL,
            _ = &mut expiry, if awaiting_pong.is_some() => break close_code::AWAY,
            _ = heartbeat.tick() => {
                if awaiting_pong.is_none() {
                    sequence = sequence.wrapping_add(1);
                    let message = Message::Text(format!(r#"{{"ping":{sequence}}}"#).into());
                    if tx.try_send(Outgoing { message, id: None, _admission: None }).is_err() {
                        break close_code::ERROR;
                    }
                    awaiting_pong = Some(sequence);
                    expiry.as_mut().reset(Instant::now() + pong_deadline);
                }
            },
            event = async { tokio::select! {
                event = events.recv() => event,
                event = forwarded.recv() => event,
            }} => match event {
                Ok(event) => {
                    if events::claimed(&control.session, &event).await {
                        let Ok(text) = serde_json::to_string(&EventEnvelope { event: &event }) else { break close_code::ERROR; };
                        if text.len() > MAX_FRAME_BYTES { break close_code::SIZE; }
                        if tx.send(Outgoing { message: Message::Text(text.into()), id: None, _admission: None }).await.is_err() { break close_code::NORMAL; }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) | Err(broadcast::error::RecvError::Closed) => break close_code::ERROR,
            },
            incoming = stream.next() => {
                let message = match incoming { Some(Ok(message)) => message, Some(Err(_)) => break close_code::SIZE, None => break close_code::NORMAL };
                let text = match message {
                    Message::Text(text) => text,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    Message::Close(_) => break close_code::NORMAL,
                    Message::Binary(_) => break close_code::POLICY,
                };
                if text.len() > MAX_FRAME_BYTES { break close_code::SIZE; }
                let (id, destination, request) = match serde_json::from_str::<Incoming>(&text) {
                    Ok(Incoming { id: None, host: None, request: None, pong: Some(pong) }) => {
                        if awaiting_pong == Some(pong) {
                            awaiting_pong = None;
                        } else {
                            break close_code::POLICY;
                        }
                        continue;
                    }
                    Ok(Incoming { id: Some(id), host, request: Some(request), pong: None }) => (id, host, request),
                    _ => break close_code::POLICY,
                };
                let Ok(admission) = Arc::clone(&control.budget).try_acquire_owned() else { break close_code::POLICY; };
                if !control.live_ids.lock().expect("request IDs poisoned").insert(id) { break close_code::POLICY; }
                let host = Arc::clone(&state.host);
                let context = Arc::clone(&state.context);
                let session = Arc::clone(&control.session);
                let requests = Arc::clone(&state.requests);
                let tx = tx.clone();
                let reply_control = Arc::clone(control);
                let admitted = control.admit(|tasks| tasks.spawn(async move {
                    let dispatched = async {
                        match relay::destination(&context, &session, destination.as_deref()).await? {
                            Destination::Here => dispatch::handle(&host, &context, &session, request).await,
                            Destination::Machine(upstream) => {
                                let mut stop = reply_control.stop.subscribe();
                                tokio::select! {
                                    _ = stop.wait_for(|closed| *closed) => Err(unauthorized("Connection was retired")),
                                    response = upstream.call(&request) => response,
                                }
                            }
                        }
                    };
                    let Some(response) = execute(&reply_control, requests, dispatched).await else { return; };
                    match serde_json::to_string(&ReplyEnvelope { id, response: &response }) {
                        Ok(text) if text.len() <= MAX_FRAME_BYTES => {
                            let _ = tx.send(Outgoing { message: Message::Text(text.into()), id: Some(id), _admission: Some(admission) }).await;
                        }
                        Ok(_) => {
                            reply_control.close_code.store(close_code::SIZE, Ordering::Relaxed);
                            reply_control.stop.send_replace(true);
                        }
                        Err(_) => {
                            reply_control.close_code.store(close_code::ERROR, Ordering::Relaxed);
                            reply_control.stop.send_replace(true);
                        }
                    }
                }));
                if admitted.is_none() { break close_code::NORMAL; }
            }
        }
    }
}

async fn stream_socket(mut socket: WebSocket, state: WebState, control: Arc<Control>) {
    let mut stop = control.stop.subscribe();
    if *stop.borrow() {
        return;
    }
    let first = tokio::select! {
        _ = stop.changed() => return,
        result = timeout(IO_TIMEOUT, async {
            loop {
                match socket.recv().await {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    message => break message,
                }
            }
        }) => result,
    };
    let open: Result<Routed<Open>, (u16, &'static str)> = match first {
        Ok(Some(Ok(Message::Binary(body)))) if body.len() <= MAX_REQUEST_FRAME_BYTES => {
            match serde_json::from_slice::<Routed<Open>>(&body) {
                Ok(
                    Routed {
                        open: Open::Rpc(_), ..
                    }
                    | Routed {
                        host: None,
                        open: Open::Events,
                    },
                ) => Err((close_code::POLICY, "unsupported stream open")),
                Ok(open) => Ok(open),
                Err(_) => Err((close_code::POLICY, "invalid stream open")),
            }
        }
        Ok(Some(Ok(Message::Binary(_)))) => Err((close_code::SIZE, "stream open too large")),
        Ok(Some(Ok(Message::Text(text)))) if text.len() > MAX_REQUEST_FRAME_BYTES => {
            Err((close_code::SIZE, "stream open too large"))
        }
        Ok(Some(Err(_))) => Err((close_code::SIZE, "stream frame too large")),
        _ => Err((close_code::POLICY, "binary stream open required")),
    };
    let open = match open {
        Ok(open) => open,
        Err((code, reason)) => {
            let _ = timeout(IO_TIMEOUT, socket.send(close(code, reason))).await;
            return;
        }
    };
    // Authority may have been retired while the open frame was in flight.
    if *stop.borrow() || !control.admitted() {
        return;
    }
    let (sink, stream) = socket.split();
    let (stream_stop, stream_rx) = watch::channel(None);
    let mut writer = StreamWriter::web(sink, stream_rx);
    let destination = if matches!(open.open, Open::Events) {
        Err(relay::routed_events_error())
    } else {
        relay::destination(&state.context, &control.session, open.host.as_deref()).await
    };
    let destination = match destination {
        Ok(destination) => destination,
        Err(error) => {
            let _ = writer.write_json(&RpcResponse::Err(error)).await;
            let _ = writer.finish().await;
            return;
        }
    };
    serve_open(
        destination,
        open.open,
        state.host,
        state.context,
        &control.session,
        writer,
        StreamReader::web(stream, stream_stop),
        stop,
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_future::pending;
    use axome_protocol::rpc::{Reply, WireError};
    use std::sync::atomic::AtomicBool;

    #[tokio::test]
    async fn retirement_fences_queued_requests_but_not_dispatched_ones() {
        let control = Control::new();
        let requests = Arc::new(Semaphore::new(0));

        // Queued behind the shared execution permit when retirement happens.
        let entered = Arc::new(AtomicBool::new(false));
        let effect = Arc::clone(&entered);
        let mut queued = Box::pin(execute(&control, Arc::clone(&requests), async move {
            effect.store(true, Ordering::SeqCst);
            Ok(Reply::AppStateDelete(()))
        }));
        assert!(pending(&mut queued).await, "request was not queued");

        // Already inside dispatch when retirement happens.
        let other = Control::new();
        let (release, resume) = tokio::sync::oneshot::channel::<()>();
        let finished = Arc::new(AtomicBool::new(false));
        let effect = Arc::clone(&finished);
        let dispatched = execute(&other, Arc::new(Semaphore::new(1)), async move {
            resume.await.unwrap();
            effect.store(true, Ordering::SeqCst);
            Ok(Reply::AppStateDelete(()))
        });
        let mut running = Box::pin(other.admit(|tasks| tasks.track_future(dispatched)).unwrap());
        assert!(
            pending(&mut running).await,
            "request did not enter dispatch"
        );

        control.retire();
        other.retire();
        assert!(
            other.admit(TaskTracker::token).is_none(),
            "retired control admitted work"
        );
        let mut drained = Box::pin(other.drained());
        assert!(
            pending(&mut drained).await,
            "control drained during dispatch"
        );

        requests.add_permits(1);
        assert!(matches!(
            queued.await,
            Some(Err(WireError::Unauthorized { .. }))
        ));
        assert!(
            !entered.load(Ordering::SeqCst),
            "queued request reached dispatch"
        );

        release.send(()).unwrap();
        assert!(matches!(running.await, Some(Ok(_))));
        drained.await;
        assert!(
            finished.load(Ordering::SeqCst),
            "dispatched request was abandoned"
        );
    }
}
