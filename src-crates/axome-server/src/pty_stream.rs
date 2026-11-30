use crate::stream::{Frame, StreamReader, StreamWriter};
use axome_core::{
    events::EventSink,
    services::{completed_runs::CompletedRun, pty::PtyReplay},
    Host, PtyStreamAttachment,
};
use axome_protocol::{
    pty::PtyKind,
    rpc::{PtyCursor, PtyDown, PtyUp, WireError},
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use tokio::sync::{mpsc, watch};

const STREAM_QUEUE_CAPACITY: usize = 4096;
/// Byte ceiling for queued replay. Chunk counts say nothing about memory, and
/// a stalled reader must not let the queue grow past a bounded window.
const STREAM_QUEUE_BYTES: usize = 16 * 1024 * 1024;

struct StreamEntry {
    attachment: Option<u64>,
    stop: watch::Sender<bool>,
}

struct FanoutState {
    // Invalidated before a run id can be reused, preventing attachment-id ABA.
    active: bool,
    next_stream_id: u64,
    streams: HashMap<u64, StreamEntry>,
}

pub(crate) struct RunFanout {
    state: Mutex<FanoutState>,
}

impl RunFanout {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(FanoutState {
                active: true,
                next_stream_id: 0,
                streams: HashMap::new(),
            }),
        }
    }

    pub(crate) fn begin(&self) -> Option<(u64, watch::Receiver<bool>)> {
        let mut state = self.state.lock();
        if !state.active {
            return None;
        }
        state.next_stream_id = state
            .next_stream_id
            .checked_add(1)
            .expect("PTY stream id overflow");
        let stream_id = state.next_stream_id;
        let (stop, receiver) = watch::channel(false);
        state.streams.insert(
            stream_id,
            StreamEntry {
                attachment: None,
                stop,
            },
        );
        Some((stream_id, receiver))
    }

    fn attach(
        &self,
        host: &Host,
        expected: &ExpectedRun,
        stream_id: u64,
        sink: EventSink<PtyReplay>,
        cursor: PtyCursor,
    ) -> AttachOutcome {
        let mut state = self.state.lock();
        if !state.active {
            return AttachOutcome::Closed;
        }
        let Some(entry) = state.streams.get_mut(&stream_id) else {
            return AttachOutcome::Closed;
        };
        if let Some(previous) = entry.attachment.take() {
            let _ = host.pty.detach_attachment(&expected.run_id, previous);
        }
        match host.pty_attach_stream(
            &expected.run_id,
            &expected.folder_path,
            expected.kind.clone(),
            sink,
            cursor,
        ) {
            Ok(PtyStreamAttachment::Live(token)) => {
                entry.attachment = Some(token);
                AttachOutcome::Attached
            }
            Ok(PtyStreamAttachment::Archived(run)) => AttachOutcome::Archived(run),
            Err(axome_core::errors::ApiError::Pty(error)) => AttachOutcome::Backpressured(error),
            Err(error) => AttachOutcome::Rejected(error.into()),
        }
    }

    /// Fences this stream's queued input without closing the run or affecting
    /// other attached streams: a blocking write already holding the fanout lock
    /// completes first, and a stale finish cannot fence another stream.
    fn finish(&self, host: &Host, run_id: &str, stream_id: u64) {
        let mut state = self.state.lock();
        let Some(entry) = state.streams.remove(&stream_id) else {
            return;
        };
        if state.active {
            if let Some(attachment) = entry.attachment {
                let _ = host.pty.detach_attachment(run_id, attachment);
            }
        }
    }

    fn input(
        &self,
        host: &Host,
        run_id: &str,
        stream_id: u64,
        input: Frame<PtyUp>,
    ) -> Result<(), String> {
        self.with_input(stream_id, |entry| {
            let Some(token) = entry.attachment else {
                return Ok(());
            };
            let backend = host.pty.attachment_backend(run_id, token, None)?;
            match input {
                Frame::Raw(bytes) => backend.write(&bytes),
                Frame::Json(PtyUp::Resize { cols, rows }) => {
                    axome_core::services::pty::validate_dimensions(cols, rows)?;
                    backend.resize(cols, rows)
                }
            }
        })
    }

    fn with_input(
        &self,
        stream_id: u64,
        input: impl FnOnce(&StreamEntry) -> Result<(), String>,
    ) -> Result<(), String> {
        let state = self.state.lock();
        if state.active {
            if let Some(entry) = state.streams.get(&stream_id) {
                return input(entry);
            }
        }
        Ok(())
    }

    pub(crate) fn cancel(&self) {
        let mut state = self.state.lock();
        state.active = false;
        for (_, entry) in state.streams.drain() {
            let _ = entry.stop.send(true);
        }
    }
}

enum AttachOutcome {
    Attached,
    Backpressured(String),
    Archived(CompletedRun),
    Rejected(WireError),
    Closed,
}

#[derive(Clone)]
struct ExpectedRun {
    run_id: String,
    folder_path: String,
    kind: PtyKind,
}

pub(crate) async fn run(
    host: Arc<Host>,
    fanout: Option<Arc<RunFanout>>,
    run_id: String,
    folder_path: String,
    terminal: PtyKind,
    cursor: PtyCursor,
    mut send: StreamWriter,
    mut recv: StreamReader,
    mut shutdown: watch::Receiver<bool>,
) {
    // An archived run may have no in-memory fanout after daemon restart.
    let fanout = fanout.unwrap_or_else(|| Arc::new(RunFanout::new()));
    let expected = ExpectedRun {
        run_id: run_id.clone(),
        folder_path,
        kind: terminal,
    };
    let opening = Arc::clone(&fanout);
    let opened = match tokio::task::spawn_blocking(move || opening.begin()).await {
        Ok(opened) => opened,
        Err(error) => {
            write_stream_error(
                &mut send,
                WireError::Internal {
                    message: format!("PTY stream open task failed: {error}"),
                },
            )
            .await;
            return;
        }
    };
    let Some((stream_id, cancelled)) = opened else {
        write_stream_error(
            &mut send,
            WireError::NotFound {
                message: format!("PTY stream closed for run: {run_id}"),
            },
        )
        .await;
        return;
    };
    let (local_stop, local_stopped) = watch::channel(false);
    let writer_host = Arc::clone(&host);
    let writer_fanout = Arc::clone(&fanout);
    let mut writer = tokio::spawn(async move {
        write_loop(
            writer_host,
            writer_fanout,
            expected,
            stream_id,
            cursor,
            send,
            cancelled,
            local_stopped,
        )
        .await
    });

    tokio::select! {
        result = &mut writer => {
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::debug!(%error, run_id, "PTY writer stopped"),
                Err(error) => tracing::warn!(%error, run_id, "PTY writer task failed"),
            }
        }
        result = read_input(Arc::clone(&host), Arc::clone(&fanout), run_id.clone(), stream_id, &mut recv) => {
            if let Err(error) = result {
                tracing::debug!(%error, run_id, "PTY reader stopped");
            }
            let _ = local_stop.send(true);
            let _ = writer.await;
        }
        changed = shutdown.changed() => {
            let _ = changed;
            let _ = local_stop.send(true);
            let _ = writer.await;
        }
    }
    let admission = Arc::clone(&host.admission).read_owned().await;

    if let Err(error) = tokio::task::spawn_blocking(move || {
        let _admission = admission;
        fanout.finish(&host, &run_id, stream_id)
    })
    .await
    {
        tracing::warn!(%error, "PTY stream close task failed");
    }
}

async fn write_loop(
    host: Arc<Host>,
    fanout: Arc<RunFanout>,
    expected: ExpectedRun,
    stream_id: u64,
    mut cursor: PtyCursor,
    mut send: StreamWriter,
    mut cancelled: watch::Receiver<bool>,
    mut stopped: watch::Receiver<bool>,
) -> Result<(), String> {
    let run_id = &expected.run_id;
    'reattach: loop {
        if *cancelled.borrow() || *stopped.borrow() {
            break;
        }
        let (sender, mut receiver) = mpsc::channel(STREAM_QUEUE_CAPACITY);
        let queued = Arc::new(AtomicUsize::new(0));
        let sink_queued = Arc::clone(&queued);
        let sink: EventSink<PtyReplay> = Arc::new(move |frame| {
            let bytes = frame_bytes(&frame);
            if sink_queued.fetch_add(bytes, Ordering::AcqRel) + bytes > STREAM_QUEUE_BYTES {
                sink_queued.fetch_sub(bytes, Ordering::AcqRel);
                return Err("PTY stream queue is over its byte budget".to_owned());
            }
            sender.try_send(frame).map_err(|error| {
                sink_queued.fetch_sub(bytes, Ordering::AcqRel);
                format!("PTY stream queue full or closed: {error}")
            })
        });
        let admission = Arc::clone(&host.admission).read_owned().await;
        let attaching = Arc::clone(&fanout);
        let attach_host = Arc::clone(&host);
        let expected = expected.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let _admission = admission;
            attaching.attach(&attach_host, &expected, stream_id, sink, cursor)
        })
        .await
        .map_err(|error| format!("PTY replay task failed: {error}"))?;
        let mut wrote = false;

        loop {
            let frame = tokio::select! {
                changed = cancelled.changed() => {
                    if changed.is_err() || *cancelled.borrow() {
                        break 'reattach;
                    }
                    continue;
                }
                changed = stopped.changed() => {
                    if changed.is_err() || *stopped.borrow() {
                        break 'reattach;
                    }
                    continue;
                }
                _ = send.stopped() => break 'reattach,
                frame = receiver.recv() => frame,
            };
            let Some(frame) = frame else { break };
            queued.fetch_sub(frame_bytes(&frame), Ordering::AcqRel);
            write_delivery(&mut send, frame, &mut cursor).await?;
            wrote = true;
        }

        match outcome {
            AttachOutcome::Attached => continue 'reattach,
            AttachOutcome::Archived(run) => {
                tokio::select! {
                    biased;
                    _ = cancelled.changed() => break,
                    result = replay_completed(&mut send, run, cursor) => return result,
                }
            }
            AttachOutcome::Rejected(error) => {
                write_stream_error(&mut send, error).await;
                return Ok(());
            }
            AttachOutcome::Backpressured(_error) if wrote => {
                tracing::debug!(
                    run_id,
                    "PTY replay queue filled; resuming from written cursor"
                );
                continue 'reattach;
            }
            AttachOutcome::Backpressured(error) => return Err(error),
            AttachOutcome::Closed => break,
        }
    }
    send.finish()
        .await
        .map_err(|error| format!("finish PTY stream: {error}"))
}

fn frame_bytes(frame: &PtyReplay) -> usize {
    match frame {
        PtyReplay::Output { bytes, .. } => bytes.len(),
        PtyReplay::Gap { .. } | PtyReplay::Event { .. } => 0,
    }
}

/// Replay a finished run from its stored transcript. Same frames a live
/// window replay produces, so the desktop cannot tell the two apart.
async fn replay_completed(
    send: &mut StreamWriter,
    completed: CompletedRun,
    mut cursor: PtyCursor,
) -> Result<(), String> {
    if cursor.output_offset < completed.output_start {
        let lost_bytes = completed.output_start - cursor.output_offset;
        write_delivery(send, PtyReplay::Gap { lost_bytes }, &mut cursor).await?;
    }
    let skip = usize::try_from(cursor.output_offset.saturating_sub(completed.output_start))
        .unwrap_or(usize::MAX)
        .min(completed.output.len());
    if skip < completed.output.len() {
        write_delivery(
            send,
            PtyReplay::Output {
                start_offset: completed.output_start + skip as u64,
                bytes: completed.output[skip..].to_vec(),
            },
            &mut cursor,
        )
        .await?;
    }
    for (sequence, event) in completed.events {
        if sequence > cursor.event_sequence {
            write_delivery(send, PtyReplay::Event { sequence, event }, &mut cursor).await?;
        }
    }
    send.write_json(&PtyDown::Event {
        sequence: cursor.event_sequence,
        event: axome_protocol::pty::PtyEvent::Synced {
            run_id: completed.run_id,
            sequence: cursor.event_sequence,
        },
    })
    .await?;
    send.finish()
        .await
        .map_err(|error| format!("finish PTY stream: {error}"))
}

async fn write_delivery(
    send: &mut StreamWriter,
    frame: PtyReplay,
    cursor: &mut PtyCursor,
) -> Result<(), String> {
    match frame {
        PtyReplay::Gap { lost_bytes } => {
            send.write_json(&PtyDown::Gap { lost_bytes }).await?;
            cursor.output_offset = cursor
                .output_offset
                .checked_add(lost_bytes)
                .ok_or_else(|| "PTY output cursor overflow".to_owned())?;
        }
        PtyReplay::Output {
            start_offset,
            bytes,
        } => {
            if start_offset != cursor.output_offset {
                return Err(format!(
                    "non-contiguous PTY output for {start_offset}: expected {}",
                    cursor.output_offset
                ));
            }
            let end_offset = start_offset
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| "PTY output cursor overflow".to_owned())?;
            send.write_raw_parts(&start_offset.to_be_bytes(), &bytes)
                .await?;
            cursor.output_offset = end_offset;
        }
        PtyReplay::Event { sequence, event } => {
            send.write_json(&PtyDown::Event { sequence, event }).await?;
            cursor.event_sequence = sequence;
        }
    }
    Ok(())
}

async fn read_input(
    host: Arc<Host>,
    fanout: Arc<RunFanout>,
    run_id: String,
    stream_id: u64,
    recv: &mut StreamReader,
) -> Result<(), String> {
    let run_id: Arc<str> = Arc::from(run_id);
    loop {
        let input = recv.read_tagged::<PtyUp>().await?;
        let admission = Arc::clone(&host.admission).read_owned().await;
        let host = Arc::clone(&host);
        let fanout = Arc::clone(&fanout);
        let id = Arc::clone(&run_id);
        // PTY I/O may block. Do not pin QUIC workers to this run's backend.
        let result = tokio::task::spawn_blocking(move || {
            let _admission = admission;
            fanout.input(&host, &id, stream_id, input)
        })
        .await
        .map_err(|error| format!("PTY input task failed: {error}"))?;
        if let Err(error) = result {
            tracing::debug!(%error, run_id = %run_id, "PTY input rejected");
        }
    }
}

async fn write_stream_error(send: &mut StreamWriter, error: WireError) {
    if let Err(write_error) = send.write_json(&PtyDown::Closed { error }).await {
        tracing::debug!(%write_error, "failed to write PTY stream error");
        return;
    }
    let _ = send.finish().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_core::services::pty::RunBackend;
    use std::sync::mpsc;
    use std::time::Duration;

    struct GatedBackend {
        writes: Arc<Mutex<Vec<Vec<u8>>>>,
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl RunBackend for GatedBackend {
        fn write(&self, data: &[u8]) -> Result<(), String> {
            self.entered.send(()).unwrap();
            self.release.lock().recv().unwrap();
            self.writes.lock().push(data.to_vec());
            Ok(())
        }
        fn resize(&self, _: u16, _: u16) -> Result<(), String> {
            Ok(())
        }
        fn kill(&self) -> Result<(), String> {
            Ok(())
        }
    }

    fn input(fanout: &RunFanout, host: &Host, stream: u64, bytes: &[u8]) -> Result<(), String> {
        fanout.with_input(stream, |_| host.pty.write("run", bytes))
    }

    #[test]
    fn finish_waits_for_running_input_and_fences_queued_input_until_next_begin() {
        let scratch = tempfile::tempdir().unwrap();
        let events: EventSink<axome_core::events::HostEvent> = Arc::new(|_| Ok(()));
        let host = Arc::new(
            Host::new(
                axome_core::HostOptions::new(
                    axome_core::HostDirs::under(scratch.path()),
                    "test.db",
                ),
                events,
            )
            .unwrap(),
        );
        let writes = Arc::new(Mutex::new(Vec::new()));
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        host.pty
            .adopt(
                "run".into(),
                Box::new(GatedBackend {
                    writes: Arc::clone(&writes),
                    entered: entered_tx,
                    release: Mutex::new(release_rx),
                }),
            )
            .unwrap();
        let fanout = Arc::new(RunFanout::new());
        let (old, _) = fanout.begin().unwrap();

        let writing = {
            let (host, fanout) = (Arc::clone(&host), Arc::clone(&fanout));
            std::thread::spawn(move || input(&fanout, &host, old, b"accepted"))
        };
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let (finished_tx, finished) = mpsc::channel();
        let finishing = {
            let (host, fanout) = (Arc::clone(&host), Arc::clone(&fanout));
            std::thread::spawn(move || {
                fanout.finish(&host, "run", old);
                finished_tx.send(()).unwrap();
            })
        };
        assert!(
            finished.recv_timeout(Duration::from_millis(100)).is_err(),
            "finish overtook an input already writing to the backend"
        );
        release.send(()).unwrap();
        writing.join().unwrap().unwrap();
        finishing.join().unwrap();

        // Queued input for the closed stream never reaches the backend.
        input(&fanout, &host, old, b"queued").unwrap();
        assert!(
            entered.try_recv().is_err(),
            "fenced input reached the backend"
        );
        assert_eq!(*writes.lock(), vec![b"accepted".to_vec()]);

        // Ordinary detach keeps the run attachable; a stale finish cannot fence it.
        let (current, _) = fanout.begin().unwrap();
        fanout.finish(&host, "run", old);
        let writing = {
            let (host, fanout) = (Arc::clone(&host), Arc::clone(&fanout));
            std::thread::spawn(move || input(&fanout, &host, current, b"current"))
        };
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
        writing.join().unwrap().unwrap();
        assert_eq!(
            *writes.lock(),
            vec![b"accepted".to_vec(), b"current".to_vec()]
        );
        host.shutdown();
    }
}
