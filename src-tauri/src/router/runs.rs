use super::{remotes::Backoff, RouterInner};
use crate::host_events::EventSink;
use crate::windows::document::{next_attachment, RunView, RunViewSubscriber, WindowDocument};
use axome_client::wire::{read_tagged_frame, write_frame, write_raw_frame, Frame};
use axome_protocol::errors::ApiError;
use axome_protocol::{
    pty::{PtyEvent, PtyKind, PtyReplay},
    rpc::{Open, PtyCursor, PtyDown, PtyUp},
};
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

pub(super) enum Upstream {
    Bytes(Vec<u8>),
    Control(PtyUp),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Terminal {
    pub server: String,
    pub folder_path: String,
    pub kind: PtyKind,
}

struct ViewStream {
    view: RunView,
    ready: bool,
    up: mpsc::Sender<Upstream>,
    stream: JoinHandle<()>,
}

impl Drop for ViewStream {
    fn drop(&mut self) {
        self.stream.abort();
    }
}

struct Run {
    terminal: Terminal,
    views: HashMap<u64, ViewStream>,
}

#[derive(Default)]
pub(crate) struct RunStreams {
    runs: Mutex<HashMap<String, Run>>,
}

impl RunStreams {
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn validate_start(&self, run_id: &str, terminal: &Terminal) -> Result<(), ApiError> {
        validate_start(&self.runs.lock(), run_id, terminal)
    }

    pub(super) fn attach(
        &self,
        router: &Arc<RouterInner>,
        run_id: String,
        terminal: Terminal,
        subscriber: RunViewSubscriber,
        dimensions: (u16, u16),
    ) -> Result<(u64, oneshot::Receiver<Result<(), ApiError>>), ApiError> {
        let mut runs = self.runs.lock();
        validate_start(&runs, &run_id, &terminal)?;
        if subscriber.view.window.is_revoked() {
            return Err(ApiError::NotFound("Terminal view is closed".into()));
        }
        let run = runs.entry(run_id.clone()).or_insert_with(|| Run {
            terminal: terminal.clone(),
            views: HashMap::new(),
        });
        let token = next_attachment();
        let (up, up_rx) = mpsc::channel(INPUT_QUEUE_CAPACITY);
        let (ready, result) = oneshot::channel();
        let task_run_id = run_id.clone();
        let router = Arc::downgrade(router);
        let stream = tokio::spawn(async move {
            run_view_stream(
                &router,
                &task_run_id,
                &terminal,
                token,
                subscriber.sink,
                subscriber.cursor,
                up_rx,
                dimensions,
                ready,
            )
            .await;
            if let Some(router) = router.upgrade() {
                router.runs.remove_view(&task_run_id, token, |_| true);
            }
        });
        run.views.insert(
            token,
            ViewStream {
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
    ) -> Result<(), ApiError> {
        let runs = self.runs.lock();
        let view = runs
            .get(run_id)
            .and_then(|run| run.views.get(&token))
            .filter(|view| {
                view.view.window.label() == window && !view.view.window.is_revoked() && view.ready
            })
            .ok_or_else(|| ApiError::Pty("No active PTY attachment".into()))?;
        view.up
            .try_send(message)
            .map_err(|error| ApiError::Pty(format!("PTY input unavailable: {error}")))
    }

    pub fn detach_view(&self, run_id: &str, window: &str, token: u64) {
        self.remove_view(run_id, token, |view| view.window.label() == window);
    }

    pub fn release_document(&self, window: &WindowDocument) {
        self.release_views(|view| view.window.same_document(window));
    }

    pub fn release_owner(&self, owner: &str) {
        self.release_views(|view| view.window.label() == owner);
    }

    fn release_views(&self, mut matches: impl FnMut(&RunView) -> bool) {
        self.runs.lock().retain(|_, run| {
            run.views.retain(|_, view| !matches(&view.view));
            !run.views.is_empty()
        });
    }

    /// Drop this desktop's views of a run its service closed.
    pub fn closed(&self, run_id: &str, server: &str, kind: &PtyKind) {
        let mut runs = self.runs.lock();
        if runs
            .get(run_id)
            .is_some_and(|run| run.terminal.server == server && &run.terminal.kind == kind)
        {
            runs.remove(run_id);
        }
    }

    pub fn server_for(&self, run_id: &str) -> Option<String> {
        self.runs
            .lock()
            .get(run_id)
            .map(|run| run.terminal.server.clone())
    }

    fn remove_view(&self, run_id: &str, token: u64, matches: impl FnOnce(&RunView) -> bool) {
        let mut runs = self.runs.lock();
        let Some(run) = runs.get_mut(run_id) else {
            return;
        };
        if run
            .views
            .get(&token)
            .is_some_and(|view| matches(&view.view))
        {
            run.views.remove(&token);
            if run.views.is_empty() {
                runs.remove(run_id);
            }
        }
    }
}

fn validate_start(
    runs: &HashMap<String, Run>,
    run_id: &str,
    terminal: &Terminal,
) -> Result<(), ApiError> {
    match runs.get(run_id) {
        Some(run) if &run.terminal != terminal => Err(ApiError::InvalidArgument(format!(
            "run id is already bound to different metadata: {run_id}"
        ))),
        _ => Ok(()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_view_stream(
    router: &Weak<RouterInner>,
    run_id: &str,
    terminal: &Terminal,
    token: u64,
    sink: EventSink<PtyReplay>,
    cursor: PtyCursor,
    mut up: mpsc::Receiver<Upstream>,
    (cols, rows): (u16, u16),
    ready: oneshot::Sender<Result<(), ApiError>>,
) {
    let mut ready = Some(ready);
    let result = stream_loop(
        router,
        run_id,
        terminal,
        token,
        &sink,
        cursor,
        &mut up,
        (cols, rows),
        &mut ready,
    )
    .await;
    if let Some(ready) = ready {
        let _ = ready.send(result);
        return;
    }
    if let Err(error) = &result {
        let _ = sink(PtyReplay::Closed {
            message: error.to_string(),
        });
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_loop(
    router: &Weak<RouterInner>,
    run_id: &str,
    terminal: &Terminal,
    token: u64,
    sink: &EventSink<PtyReplay>,
    mut cursor: PtyCursor,
    up: &mut mpsc::Receiver<Upstream>,
    (cols, rows): (u16, u16),
    ready: &mut Option<oneshot::Sender<Result<(), ApiError>>>,
) -> Result<(), ApiError> {
    let server = &terminal.server;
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
            .open_stream(
                None,
                Open::Pty {
                    run_id: run_id.to_owned(),
                    folder_path: terminal.folder_path.clone(),
                    terminal: terminal.kind.clone(),
                    cursor,
                },
            )
            .await
        {
            Ok(streams) => streams,
            Err(error) if ready.is_some() => return Err(super::remote_error(server, error)),
            Err(_) => {
                evict_closed(router, server, &client).await;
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
                    Ok(Frame::Raw(body)) => consume_output(&mut cursor, sink, body)?,
                    Ok(Frame::Json(PtyDown::Reset { cursor: next, lost_bytes })) => {
                        if cursor.incarnation.is_some() && cursor.incarnation != next.incarnation {
                            // Input queued for the old process must not reach its replacement.
                            pending = None;
                            while up.try_recv().is_ok() {}
                        }
                        sink(PtyReplay::Reset { cursor: next, lost_bytes }).map_err(ApiError::Pty)?;
                        cursor = next;
                    }
                    Ok(Frame::Json(PtyDown::Event { sequence, event })) => {
                        if let PtyEvent::Synced { exited, .. } = event {
                            if !exited && ready.is_some() {
                                // Resize only on first attach; reconnect must not undo another view's newer resize.
                                write_frame(&mut send, &PtyUp::Resize { cols, rows }).await
                                    .map_err(|error| super::remote_error(server, error))?;
                            }
                            sink(PtyReplay::Event { sequence, event }).map_err(ApiError::Pty)?;
                            acknowledge(router, run_id, token, ready)?;
                            if exited { return Ok(()); }
                            synced = true;
                            backoff.reset();
                        } else if sequence > cursor.event_sequence {
                            let exit = matches!(event, PtyEvent::Exit { .. });
                            sink(PtyReplay::Event { sequence, event }).map_err(ApiError::Pty)?;
                            cursor.event_sequence = sequence;
                            if exit && synced { return Ok(()); }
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
        evict_closed(router, server, &client).await;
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
        if !inner.runs.ready(run_id, token) {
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
) -> Result<(), axome_client::RemoteError> {
    match message {
        Upstream::Bytes(bytes) => write_raw_frame(send, bytes).await,
        Upstream::Control(control) => write_frame(send, control).await,
    }
}

fn consume_output(
    cursor: &mut PtyCursor,
    sink: &EventSink<PtyReplay>,
    mut body: Vec<u8>,
) -> Result<(), ApiError> {
    let invalid = || ApiError::Pty("Invalid PTY output offset".into());
    let start = u64::from_be_bytes(body.get(..8).ok_or_else(invalid)?.try_into().unwrap());
    if cursor.incarnation.is_none() || start != cursor.output_offset {
        return Err(invalid());
    }
    body.drain(..8);
    let end = start.checked_add(body.len() as u64).ok_or_else(invalid)?;
    sink(PtyReplay::Output {
        start_offset: start,
        bytes: body,
    })
    .map_err(ApiError::Pty)?;
    cursor.output_offset = end;
    Ok(())
}

/// Drops the shared connection only once it has closed. A stream that ends on a live
/// connection (the daemon closed this run's view) says nothing about the other streams
/// on it, so the loop reopens just this one.
async fn evict_closed(
    router: &Weak<RouterInner>,
    server: &str,
    client: &Arc<axome_client::RemoteClient>,
) {
    if !client.is_closed() {
        return;
    }
    if let Some(router) = router.upgrade() {
        router.evict(server, client).await;
    }
}
