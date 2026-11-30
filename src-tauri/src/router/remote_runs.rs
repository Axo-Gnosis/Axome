use super::{remotes::Backoff, RouterInner};
use axome_core::{
    errors::ApiError,
    events::EventSink,
    services::pty::{next_attachment, PtyView, PtyViewSubscriber, PtyWindow, RunBackend},
    Host,
};
use axome_protocol::{
    pty::{PtyEvent, PtyKind},
    rpc::{Open, PtyCursor, PtyDown, PtyUp, Request},
};
use axome_remote::wire::{read_tagged_frame, write_frame, write_raw_frame, Frame};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

const INPUT_QUEUE_CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RemoteRunKind {
    Shell,
    Task,
}

impl RemoteRunKind {
    pub(crate) fn stop_request(self, run_id: String, folder_path: String) -> Request {
        match self {
            Self::Shell => Request::ShellStop {
                run_id,
                folder_path,
            },
            Self::Task => Request::TasksStop {
                run_id,
                folder_path,
            },
        }
    }

    pub(crate) fn matches(self, kind: &PtyKind) -> bool {
        (self == Self::Shell) == matches!(kind, PtyKind::Shell { .. })
    }
}

pub(super) enum Upstream {
    Bytes(Vec<u8>),
    Control(PtyUp),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct RemoteTerminal {
    pub server: String,
    pub folder_path: String,
    pub kind: PtyKind,
}

struct RemoteView {
    view: PtyView,
    ready: bool,
    up: mpsc::Sender<Upstream>,
    stream: JoinHandle<()>,
}

impl Drop for RemoteView {
    fn drop(&mut self) {
        self.stream.abort();
    }
}

struct RemoteRun {
    terminal: RemoteTerminal,
    views: HashMap<u64, RemoteView>,
}

#[derive(Default)]
pub(crate) struct RemoteRunService {
    runs: Mutex<HashMap<String, RemoteRun>>,
}

impl RemoteRunService {
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn validate_start(
        &self,
        host: &Host,
        run_id: &str,
        terminal: &RemoteTerminal,
    ) -> Result<(), ApiError> {
        validate_start(&self.runs.lock(), host, run_id, terminal)
    }

    pub(super) fn adopt(
        &self,
        router: &Arc<RouterInner>,
        run_id: String,
        terminal: RemoteTerminal,
        subscriber: PtyViewSubscriber,
        dimensions: (u16, u16),
    ) -> Result<(u64, oneshot::Receiver<Result<(), ApiError>>), ApiError> {
        let host = &router.host;
        let mut runs = self.runs.lock();
        validate_start(&runs, host, &run_id, &terminal)?;
        if subscriber.view.window.is_revoked() {
            return Err(ApiError::NotFound("Terminal view is closed".into()));
        }
        if !runs.contains_key(&run_id) {
            host.pty
                .adopt(run_id.clone(), Box::new(RemoteProxy))
                .map_err(ApiError::Pty)?;
            runs.insert(
                run_id.clone(),
                RemoteRun {
                    terminal: terminal.clone(),
                    views: HashMap::new(),
                },
            );
        }
        let token = next_attachment();
        let (up, up_rx) = mpsc::channel(INPUT_QUEUE_CAPACITY);
        let (ready, result) = oneshot::channel();
        let task_run_id = run_id.clone();
        let router = Arc::downgrade(router);
        let stream = tokio::spawn(async move {
            let result = run_view_stream(
                &router,
                &task_run_id,
                &terminal,
                token,
                subscriber.subscriber,
                up_rx,
                dimensions,
                ready,
            )
            .await;
            if let Some(router) = router.upgrade() {
                if let Err(error) = result {
                    tracing::debug!(run_id = %task_run_id, %error, "remote PTY view ended");
                }
                router
                    .remote_runs
                    .finish_view(&router.host, &task_run_id, token);
            }
        });
        runs.get_mut(&run_id)
            .expect("proxy registered")
            .views
            .insert(
                token,
                RemoteView {
                    view: subscriber.view,
                    ready: false,
                    up,
                    stream,
                },
            );
        Ok((token, result))
    }

    fn ready(&self, run_id: &str, token: u64) -> bool {
        let mut runs = self.runs.lock();
        let Some(run) = runs.get_mut(run_id) else {
            return false;
        };
        let Some(current) = run.views.get(&token) else {
            return false;
        };
        if current.view.window.is_revoked()
            || run
                .views
                .iter()
                .any(|(&id, view)| id > token && view.ready && view.view.same_view(&current.view))
        {
            return false;
        }
        let key = current.view.clone();
        run.views
            .retain(|&id, view| id >= token || !view.view.same_view(&key));
        run.views
            .get_mut(&token)
            .expect("current view retained")
            .ready = true;
        true
    }

    pub(super) fn input(
        &self,
        run_id: &str,
        window: &str,
        token: u64,
        message: Upstream,
    ) -> Option<Result<(), ApiError>> {
        let runs = self.runs.lock();
        let view = runs.get(run_id)?.views.get(&token)?;
        if view.view.window.label() != window || view.view.window.is_revoked() || !view.ready {
            return Some(Err(ApiError::Pty("No active remote PTY attachment".into())));
        }
        Some(
            view.up
                .try_send(message)
                .map_err(|error| ApiError::Pty(format!("remote PTY input unavailable: {error}"))),
        )
    }

    pub fn detach_view(&self, host: &Host, run_id: &str, window: &str, token: u64) -> bool {
        let mut runs = self.runs.lock();
        let Some(run) = runs.get_mut(run_id) else {
            return false;
        };
        if !run
            .views
            .get(&token)
            .is_some_and(|view| view.view.window.label() == window)
        {
            return false;
        }
        run.views.remove(&token);
        remove_empty(&mut runs, host, run_id);
        true
    }

    pub fn release_document(&self, host: &Host, window: &PtyWindow) {
        self.release_views(host, |view| view.window.same_document(window));
    }

    pub fn release_owner(&self, host: &Host, owner: &str) {
        self.release_views(host, |view| view.window.label() == owner);
    }

    fn release_views(&self, host: &Host, mut matches: impl FnMut(&PtyView) -> bool) {
        let mut runs = self.runs.lock();
        let mut empty = Vec::new();
        for (id, run) in runs.iter_mut() {
            run.views.retain(|_, view| !matches(&view.view));
            if run.views.is_empty() {
                empty.push(id.clone());
            }
        }
        for id in empty {
            remove_empty(&mut runs, host, &id);
        }
    }

    pub fn stopped(&self, host: &Host, run_id: &str, server: &str, kind: RemoteRunKind) {
        let mut runs = self.runs.lock();
        if let Some(run) = runs
            .get_mut(run_id)
            .filter(|run| run.terminal.server == server && kind.matches(&run.terminal.kind))
        {
            run.views.clear();
            remove_empty(&mut runs, host, run_id);
        }
    }

    pub fn server_for(&self, run_id: &str) -> Option<String> {
        self.runs
            .lock()
            .get(run_id)
            .map(|run| run.terminal.server.clone())
    }

    fn complete_from_view(&self, host: &Host, run_id: &str, token: u64, code: Option<i32>) {
        let runs = self.runs.lock();
        // A detached stream must not report exit for a reused run ID.
        if runs
            .get(run_id)
            .is_some_and(|run| run.views.contains_key(&token))
        {
            let _ = host.pty.complete_adopted(run_id, code);
        }
    }

    fn finish_view(&self, host: &Host, run_id: &str, token: u64) {
        let mut runs = self.runs.lock();
        if let Some(run) = runs.get_mut(run_id) {
            run.views.remove(&token);
            remove_empty(&mut runs, host, run_id);
        }
    }
}

fn remove_empty(runs: &mut HashMap<String, RemoteRun>, host: &Host, run_id: &str) {
    if runs.get(run_id).is_some_and(|run| run.views.is_empty()) {
        let _ = host.pty.detach_adopted(run_id);
        runs.remove(run_id);
    }
}

fn validate_start(
    runs: &HashMap<String, RemoteRun>,
    host: &Host,
    run_id: &str,
    terminal: &RemoteTerminal,
) -> Result<(), ApiError> {
    match runs.get(run_id) {
        Some(run) if &run.terminal != terminal => Err(ApiError::InvalidArgument(format!(
            "run id is already bound to different metadata: {run_id}"
        ))),
        None if host.pty.run_state(run_id).is_some() => Err(ApiError::InvalidArgument(format!(
            "run id is already bound to a local PTY: {run_id}"
        ))),
        _ => Ok(()),
    }
}

/// Keeps the shared local PTY ID reserved. Remote input always travels on its
/// own view's stream, and only folder-routed stop can stop the daemon process.
struct RemoteProxy;

impl RunBackend for RemoteProxy {
    fn write(&self, _: &[u8]) -> Result<(), String> {
        Err("Remote input requires a view attachment".into())
    }
    fn resize(&self, _: u16, _: u16) -> Result<(), String> {
        Err("Remote resize requires a view attachment".into())
    }
    fn kill(&self) -> Result<(), String> {
        Err("Remote stop requires a routed folder".into())
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_view_stream(
    router: &Weak<RouterInner>,
    run_id: &str,
    terminal: &RemoteTerminal,
    token: u64,
    subscriber: axome_core::services::pty::PtySubscriber,
    mut up: mpsc::Receiver<Upstream>,
    (cols, rows): (u16, u16),
    ready: oneshot::Sender<Result<(), ApiError>>,
) -> Result<(), ApiError> {
    let mut ready = Some(ready);
    let result = stream_loop(
        router,
        run_id,
        terminal,
        token,
        &subscriber.output,
        &subscriber.events,
        &mut up,
        (cols, rows),
        &mut ready,
    )
    .await;
    if let Some(ready) = ready {
        let _ = ready.send(result);
        return Ok(());
    }
    if let Err(error) = &result {
        let _ = (subscriber.events)(PtyEvent::Error {
            run_id: run_id.to_owned(),
            message: error.to_string(),
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn stream_loop(
    router: &Weak<RouterInner>,
    run_id: &str,
    terminal: &RemoteTerminal,
    token: u64,
    output: &EventSink<Vec<u8>>,
    events: &EventSink<PtyEvent>,
    up: &mut mpsc::Receiver<Upstream>,
    (cols, rows): (u16, u16),
    ready: &mut Option<oneshot::Sender<Result<(), ApiError>>>,
) -> Result<(), ApiError> {
    let server = &terminal.server;
    let mut cursor = PtyCursor::default();
    let mut pending = None;
    let mut backoff = Backoff::default();
    let closed = || ApiError::NotFound("Terminal view is closed".into());
    loop {
        let Some(inner) = router.upgrade() else {
            return Err(closed());
        };
        inner.emit_run_status(run_id, "reconnecting");
        let client = inner.client(server).await;
        drop(inner);
        let client = match client {
            Ok(client) => client,
            Err(error) if ready.is_some() => return Err(error),
            Err(_) => {
                backoff.wait().await;
                continue;
            }
        };
        let (mut send, mut recv) = match client
            .open_stream(Open::Pty {
                run_id: run_id.to_owned(),
                folder_path: terminal.folder_path.clone(),
                terminal: terminal.kind.clone(),
                cursor,
            })
            .await
        {
            Ok(streams) => streams,
            Err(error) if ready.is_some() => return Err(super::remote_error(server, error)),
            Err(_) => {
                evict_failed(router, server, &client).await;
                backoff.wait().await;
                continue;
            }
        };
        let mut synced = false;
        loop {
            tokio::select! {
                message = async {
                    if pending.is_some() { pending.take() } else { up.recv().await }
                }, if synced => {
                    let Some(message) = message else { return Ok(()); };
                    if send_upstream(&mut send, &message).await.is_err() { pending = Some(message); break; }
                }
                frame = read_tagged_frame::<PtyDown>(&mut recv) => match frame {
                    Ok(Frame::Raw(body)) => consume_output(run_id, &mut cursor, output, events, body),
                    Ok(Frame::Json(PtyDown::Gap { lost_bytes })) => {
                        cursor.output_offset = cursor.output_offset.saturating_add(lost_bytes);
                        let _ = events(PtyEvent::Error { run_id: run_id.to_owned(), message: format!("{lost_bytes} bytes of output were lost while disconnected") });
                    }
                    Ok(Frame::Json(PtyDown::Event { sequence, event })) => {
                        if matches!(event, PtyEvent::Synced { .. }) {
                            if ready.is_some() {
                                // Resize only on the first attach; reconnect must not undo another view's newer resize.
                                if let Err(error) = write_frame(&mut send, &PtyUp::Resize { cols, rows }).await {
                                    return Err(super::remote_error(server, error));
                                }
                            }
                            cursor.event_sequence = cursor.event_sequence.max(sequence);
                            synced = true;
                            backoff.reset();
                            let _ = events(event);
                            acknowledge(router, run_id, token, ready)?;
                        } else if sequence > cursor.event_sequence {
                            cursor.event_sequence = sequence;
                            if let PtyEvent::Exit { code, .. } = event {
                                if let Some(inner) = router.upgrade() {
                                    inner.remote_runs.complete_from_view(&inner.host, run_id, token, code);
                                }
                                let _ = events(event);
                                acknowledge(router, run_id, token, ready)?;
                                return Ok(());
                            }
                            let _ = events(event);
                        }
                    }
                    Ok(Frame::Json(PtyDown::Closed { error })) => return Err(error.into()),
                    Err(error) if ready.is_some() => return Err(super::remote_error(server, error)),
                    Err(_) => break,
                },
                _ = client.closed() => break,
            }
        }
        if ready.is_some() {
            return Err(ApiError::Pty(
                "Daemon disconnected before acknowledging PTY replay".into(),
            ));
        }
        evict_failed(router, server, &client).await;
        backoff.wait().await;
    }
}

fn acknowledge(
    router: &Weak<RouterInner>,
    run_id: &str,
    token: u64,
    ready: &mut Option<oneshot::Sender<Result<(), ApiError>>>,
) -> Result<(), ApiError> {
    let Some(inner) = router.upgrade() else {
        return Err(ApiError::NotFound("Terminal view is closed".into()));
    };
    if let Some(reply) = ready.take() {
        if !inner.remote_runs.ready(run_id, token) {
            let error = ApiError::NotFound("Terminal view is closed".into());
            let _ = reply.send(Err(ApiError::NotFound("Terminal view is closed".into())));
            return Err(error);
        }
        reply
            .send(Ok(()))
            .map_err(|_| ApiError::NotFound("Terminal view is closed".into()))?;
    }
    inner.emit_run_status(run_id, "connected");
    Ok(())
}

async fn send_upstream(
    send: &mut quinn::SendStream,
    message: &Upstream,
) -> Result<(), axome_remote::RemoteError> {
    match message {
        Upstream::Bytes(bytes) => write_raw_frame(send, bytes).await,
        Upstream::Control(control) => write_frame(send, control).await,
    }
}

fn consume_output(
    run_id: &str,
    cursor: &mut PtyCursor,
    output: &EventSink<Vec<u8>>,
    events: &EventSink<PtyEvent>,
    mut body: Vec<u8>,
) {
    if body.len() < 8 {
        let _ = events(PtyEvent::Error {
            run_id: run_id.to_owned(),
            message: "remote PTY sent an output frame without an offset".to_owned(),
        });
        return;
    }
    let start = u64::from_be_bytes(body[..8].try_into().expect("eight-byte slice"));
    let output_len = body.len() - 8;
    let end = start.saturating_add(output_len as u64);
    if end <= cursor.output_offset {
        return;
    }
    if start > cursor.output_offset {
        let lost = start - cursor.output_offset;
        let _ = events(PtyEvent::Error {
            run_id: run_id.to_owned(),
            message: format!("{lost} bytes of output were lost while disconnected"),
        });
        cursor.output_offset = start;
    }
    let skip = usize::try_from(cursor.output_offset.saturating_sub(start))
        .unwrap_or(usize::MAX)
        .min(output_len);
    body.drain(..8 + skip);
    cursor.output_offset = end;
    if !body.is_empty() {
        let _ = output(body);
    }
}

async fn evict_failed(
    router: &Weak<RouterInner>,
    server: &str,
    client: &Arc<axome_remote::RemoteClient>,
) {
    if let Some(router) = router.upgrade() {
        router.evict(server, client).await;
    }
}
