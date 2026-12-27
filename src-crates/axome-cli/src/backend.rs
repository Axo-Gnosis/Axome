//! Local iroh connection to this computer's Axome service.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use anyhow::{anyhow, Result};
use axome_client::{
    local,
    transport::{RecvStream, SendStream},
    wire::read_stream_frame,
    Client, ClientError,
};
use axome_protocol::{
    axo::AxoExtensionProblem,
    chat::{ChatEvent, ChatState},
    errors::ApiError,
    local::HostDirs,
    memory::MemoryCaptureRun,
    rpc::{ChatDown, EventFrame, HostEventWire, Open},
    session::ChatRow,
};
use futures_util::{Stream, StreamExt};
use tokio::{runtime::Runtime, sync::mpsc};

/// Lightweight, cloneable host notifications for the CLI event loop.
#[derive(Debug, Clone)]
pub enum HostNotice {
    ModelsChanged,
    UsageChanged,
    ExtensionsChanged,
    ChatsChanged,
    NotesChanged,
    NixChanged,
    SettingsChanged,
    MemoryCaptureChanged(MemoryCaptureRun),
    ExtensionStopped {
        id: String,
        problem: AxoExtensionProblem,
    },
    /// Events were lost: re-read everything a change notice would.
    Resync,
}

/// The service's notices for this CLI. Queued `Resync`s collapse into one:
/// a burst of them asks for one re-read, not one per frame.
pub(crate) struct HostNotices {
    notices: mpsc::Receiver<HostNotice>,
    resync_queued: Arc<AtomicBool>,
}

impl HostNotices {
    fn forward<E: Send>(
        events: impl Stream<Item = Result<EventFrame, E>> + Send + 'static,
    ) -> Self {
        let (tx, notices) = mpsc::channel(128);
        let resync_queued = Arc::new(AtomicBool::new(false));
        let queued = Arc::clone(&resync_queued);
        tokio::spawn(async move {
            tokio::pin!(events);
            while let Some(Ok(frame)) = events.next().await {
                let notice = match frame {
                    // The CLI is local-only: events relayed from other machines are not ours.
                    EventFrame::Host { host: None, event } => map_host_event(event),
                    EventFrame::Resync if !queued.swap(true, Ordering::AcqRel) => {
                        Some(HostNotice::Resync)
                    }
                    _ => None,
                };
                if let Some(notice) = notice {
                    if tx.send(notice).await.is_err() {
                        break;
                    }
                }
            }
        });
        Self {
            notices,
            resync_queued,
        }
    }

    pub(crate) async fn recv(&mut self) -> Option<HostNotice> {
        let notice = self.notices.recv().await;
        if matches!(notice, Some(HostNotice::Resync)) {
            // Cleared before the re-read runs, so a later loss gets its own.
            self.resync_queued.store(false, Ordering::Release);
        }
        notice
    }
}

/// Active subscription to a chat session's event stream.
/// Detaches automatically when dropped.
pub struct ChatSubscription {
    pub attach_id: String,
    pub events: mpsc::UnboundedReceiver<ChatEvent>,
}

impl ChatSubscription {
    async fn initialize(mut self, expected: &str) -> Result<(Box<ChatState>, Self)> {
        let event = tokio::time::timeout(std::time::Duration::from_secs(3), self.events.recv())
            .await
            .map_err(|_| anyhow!("timed out waiting for session snapshot"))?
            .ok_or_else(|| anyhow!("session ended before initial snapshot"))?;
        match event {
            ChatEvent::Snapshot { state } if state.session_id == expected => Ok((state, self)),
            ChatEvent::Snapshot { state } => Err(anyhow!(
                "expected session {expected}, received {}",
                state.session_id
            )),
            ChatEvent::Closed { message, .. } | ChatEvent::Error { message } => {
                Err(anyhow!("{message}"))
            }
            _ => Err(anyhow!("expected initial session snapshot")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_of_resyncs_queues_one_reread_and_a_later_one_another() {
        // One thread: the forwarder drains every queued frame before the first `recv` returns.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let chats = || EventFrame::Host {
                host: None,
                event: HostEventWire::ChatsChanged(()),
            };
            let (tx, mut rx) = mpsc::unbounded_channel::<Result<EventFrame, ()>>();
            let mut notices =
                HostNotices::forward(futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx)));
            for frame in [
                EventFrame::Resync,
                EventFrame::Resync,
                chats(),
                EventFrame::Resync,
            ] {
                tx.send(Ok(frame)).unwrap();
            }
            assert!(matches!(notices.recv().await, Some(HostNotice::Resync)));
            assert!(matches!(
                notices.recv().await,
                Some(HostNotice::ChatsChanged)
            ));
            tx.send(Ok(EventFrame::Resync)).unwrap();
            drop(tx);
            assert!(matches!(notices.recv().await, Some(HostNotice::Resync)));
            assert!(notices.recv().await.is_none());
        });
    }

    #[test]
    fn reconnect_to_service_can_reattach_after_cli_shutdown() -> Result<()> {
        use axome_protocol::chat::{ChatServiceTier, ChatThinking};
        let root = tempfile::tempdir()?;
        let dirs = HostDirs::under(root.path());
        let folder = root.path().to_string_lossy().into_owned();
        std::fs::create_dir_all(&dirs.config)?;
        std::fs::write(
            dirs.models_path(),
            r#"{"providers":{"test":{"api":"openai-completions","baseUrl":"http://127.0.0.1:9/v1","models":[{"id":"m","input":["text"]}]}}}"#,
        )?;
        let runtime = Runtime::new()?;
        let service = runtime.block_on(axome_server::serve(axome_server::ServeOptions {
            dirs: dirs.clone(),
            listen: None,
            config_file: None,
            web_assets_dir: None,
            bun: None,
            web_heartbeat: Default::default(),
            desktop_command: None,
        }))?;
        // Never fall through to starting the user's installed service in a test.
        assert_eq!(
            local::discover(&dirs)?.address,
            service.local_addr.to_string()
        );
        let first = Backend::connect(dirs.clone())?;
        let id = first.runtime.block_on(async {
            first.set_folder(&folder, None).await?;
            let id = first
                .in_folder(&folder, async |c, path| {
                    c.chat_create(
                        path,
                        "test/m".into(),
                        ChatThinking::Off,
                        ChatServiceTier::default(),
                    )
                    .await
                })
                .await?;
            let _sub = first.chat_attach(folder.clone(), id.clone()).await?;
            first.shutdown();
            Ok::<_, anyhow::Error>(id)
        })?;
        drop(first);
        local::discover(&dirs)?;
        let next = Backend::connect(dirs)?;
        let (snapshot, _sub) = next
            .runtime
            .block_on(next.chat_attach(folder, id.clone()))?;
        assert_eq!(snapshot.session_id, id);
        next.shutdown();
        runtime.block_on(service.shutdown());
        Ok(())
    }

    #[tokio::test]
    async fn initialized_subscription_preserves_events_after_snapshot() {
        let (tx, events) = mpsc::unbounded_channel();
        let state = Box::new(crate::state::test_chat());
        let id = state.session_id.clone();
        tx.send(ChatEvent::Snapshot { state }).unwrap();
        tx.send(ChatEvent::Reconnecting).unwrap();
        let sub = ChatSubscription {
            attach_id: "new".into(),
            events,
        };
        let (snapshot, mut active) = sub.initialize(&id).await.unwrap();
        assert_eq!(snapshot.session_id, id);
        assert!(matches!(
            active.events.try_recv(),
            Ok(ChatEvent::Reconnecting)
        ));
    }

    #[tokio::test]
    async fn attachment_requires_matching_snapshot_and_detaches_on_failure() {
        for event in [
            None,
            Some(ChatEvent::Closed {
                message: "gone".into(),
                missing: true,
            }),
            Some(ChatEvent::Error {
                message: "gone".into(),
            }),
            Some(ChatEvent::Reconnecting),
            Some(ChatEvent::Snapshot {
                state: Box::new(crate::state::test_chat()),
            }),
        ] {
            let (tx, mut events) = mpsc::unbounded_channel();
            let has_message = matches!(
                event,
                Some(ChatEvent::Closed { .. } | ChatEvent::Error { .. })
            );
            if let Some(event) = event {
                tx.send(event).unwrap();
            } else {
                events.close();
            }
            let sub = ChatSubscription {
                attach_id: "a".into(),
                events,
            };
            let err = sub.initialize("other").await.err().unwrap();
            if has_message {
                assert_eq!(err.to_string(), "gone");
            }
            assert!(tx.is_closed());
        }
    }
}

fn map_host_event(event: HostEventWire) -> Option<HostNotice> {
    match event {
        HostEventWire::ModelsChanged(()) => Some(HostNotice::ModelsChanged),
        HostEventWire::UsageChanged(()) => Some(HostNotice::UsageChanged),
        HostEventWire::ExtensionsChanged(()) => Some(HostNotice::ExtensionsChanged),
        HostEventWire::ChatsChanged(()) => Some(HostNotice::ChatsChanged),
        HostEventWire::NotesChanged(_) => Some(HostNotice::NotesChanged),
        HostEventWire::NixChanged(_) => Some(HostNotice::NixChanged),
        HostEventWire::SettingsChanged(_) => Some(HostNotice::SettingsChanged),
        HostEventWire::MemoryCaptureChanged(ev) => {
            Some(HostNotice::MemoryCaptureChanged(ev.capture))
        }
        HostEventWire::ExtensionStopped { id, problem, .. } => {
            Some(HostNotice::ExtensionStopped { id, problem })
        }
        _ => None,
    }
}

/// The service ended the connection on a requested quit.
#[derive(Debug)]
pub struct ServiceQuit;

impl std::fmt::Display for ServiceQuit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The Axome service quit.")
    }
}

impl std::error::Error for ServiceQuit {}

pub struct Backend {
    pub runtime: Runtime,
    pub client: Arc<Client>,
    dirs: HostDirs,
}

impl Backend {
    pub fn connect(dirs: HostDirs) -> Result<Self> {
        let runtime = Runtime::new()?;
        let client = runtime.block_on(async {
            let service = local::ensure_running(&dirs).await?;
            local::connect(&dirs, &service).await
        })?;
        Ok(Self {
            runtime,
            client: Arc::new(client),
            dirs,
        })
    }

    pub(crate) fn config_dir(&self) -> &Path {
        &self.dirs.config
    }

    pub(crate) async fn call<T>(
        &self,
        op: impl AsyncFnOnce(&Client) -> Result<T, ClientError>,
    ) -> Result<T, ApiError> {
        op(&self.client).await.map_err(ApiError::from)
    }

    pub(crate) async fn in_folder<T>(
        &self,
        folder: &str,
        op: impl AsyncFnOnce(&Client, String) -> Result<T, ClientError>,
    ) -> Result<T, ApiError> {
        op(&self.client, folder.to_owned())
            .await
            .map_err(ApiError::from)
    }

    pub(crate) async fn chats(&self) -> Result<Vec<ChatRow>, ApiError> {
        Ok(self.call(async |c| c.chats_list().await).await?.chats)
    }

    pub(crate) async fn resume(&self, folder: &str, id: &str) -> Result<(), ApiError> {
        self.in_folder(folder, async |c, folder| {
            c.chat_resume(folder, id.to_owned()).await
        })
        .await
    }

    pub(crate) async fn set_folder(&self, path: &str, previous: Option<&str>) -> Result<()> {
        self.client
            .folder_claim(path.to_owned())
            .await
            .map_err(ApiError::from)?;
        if let Some(previous) = previous {
            self.client
                .folder_release(previous.to_owned())
                .await
                .map_err(ApiError::from)?;
        }
        Ok(())
    }

    pub(crate) async fn subscribe_host_events(&self) -> Result<HostNotices> {
        Ok(HostNotices::forward(self.client.events().await?))
    }

    pub(crate) async fn chat_attach(
        &self,
        folder_path: String,
        session_id: String,
    ) -> Result<(Box<ChatState>, ChatSubscription)> {
        let attach_id = uuid::Uuid::new_v4().to_string();
        let (send, recv) = self
            .client
            .open_stream(
                None,
                Open::Chat {
                    attach_id: attach_id.clone(),
                    folder_path: folder_path.clone(),
                    session_id: session_id.clone(),
                },
            )
            .await?;
        let (tx, events) = mpsc::unbounded_channel();
        tokio::spawn(forward_chat(
            Arc::clone(&self.client),
            attach_id.clone(),
            folder_path,
            session_id.clone(),
            send,
            recv,
            tx,
        ));
        ChatSubscription { attach_id, events }
            .initialize(&session_id)
            .await
    }

    pub(crate) async fn folder_env(&self, folder: String) -> Result<HashMap<String, String>> {
        Ok(self.call(async |c| c.folder_env(folder).await).await?)
    }

    pub(crate) fn shutdown(&self) {
        self.client.close();
    }

    /// `error` as the connection's close reason when the service quit, so the
    /// answer does not depend on which stream noticed the close first.
    pub(crate) fn close_reason(&self, error: anyhow::Error) -> anyhow::Error {
        if self.client.closed_by_quit() {
            ServiceQuit.into()
        } else {
            error
        }
    }
}

const MAX_CHAT_RECONNECT_ATTEMPTS: u32 = 5;

fn chat_reconnect_delay(attempt: u32) -> std::time::Duration {
    let ms = 100_u64.saturating_mul(1_u64 << attempt.saturating_sub(1).min(5));
    std::time::Duration::from_millis(ms.min(2_000))
}

// The service detaches when we drop the send half, including on snapshot timeout.
async fn forward_chat(
    client: Arc<Client>,
    attach_id: String,
    folder_path: String,
    session_id: String,
    send: SendStream,
    mut recv: RecvStream,
    tx: mpsc::UnboundedSender<ChatEvent>,
) {
    let mut active_send = Some(send);
    let mut initialized = false;
    let mut attempts = 0_u32;
    let mut reconnecting_sent = false;
    loop {
        let frame = tokio::select! {
            _ = tx.closed() => break,
            frame = read_stream_frame::<ChatDown>(&mut recv) => frame,
        };
        let transient_error = match frame {
            Ok(Ok(ChatDown::Event { event })) => {
                let event = *event;
                match &event {
                    ChatEvent::Snapshot { .. } => {
                        initialized = true;
                        attempts = 0;
                        reconnecting_sent = false;
                    }
                    ChatEvent::Reconnecting => {
                        reconnecting_sent = true;
                    }
                    _ => {}
                }
                let closed = matches!(event, ChatEvent::Closed { .. });
                if tx.send(event).is_err() || closed {
                    break;
                }
                continue;
            }
            // A closed or refused attach (folder gone, cannot route) ends the chat.
            // Stream-level EOF/transport errors fall through to the bounded reconnect loop
            // for `Reconnecting` + EOF lag recovery.
            Ok(Ok(ChatDown::Closed { error }) | Err(error)) => {
                let _ = tx.send(ChatEvent::Closed {
                    missing: matches!(
                        error,
                        axome_protocol::rpc::WireError::NotFound { .. }
                            | axome_protocol::rpc::WireError::FolderMissing { .. }
                    ),
                    message: ApiError::from(error).to_string(),
                });
                break;
            }
            Err(error) => error.to_string(),
        };

        // Drop the previous send half so the server detaches it before we retry.
        active_send.take();

        let mut last_error = transient_error;
        if !initialized || client.closed_by_quit() || client.connection().close_reason().is_some() {
            let _ = tx.send(ChatEvent::Closed {
                message: last_error,
                missing: false,
            });
            break;
        }
        let reconnected = loop {
            if attempts >= MAX_CHAT_RECONNECT_ATTEMPTS {
                break None;
            }
            attempts += 1;
            if !reconnecting_sent {
                reconnecting_sent = true;
                if tx.send(ChatEvent::Reconnecting).is_err() {
                    return;
                }
            }
            let delay = chat_reconnect_delay(attempts);
            tokio::select! {
                _ = tx.closed() => return,
                _ = tokio::time::sleep(delay) => {}
            }
            if client.closed_by_quit() || client.connection().close_reason().is_some() {
                break None;
            }
            match client
                .open_stream(
                    None,
                    Open::Chat {
                        attach_id: attach_id.clone(),
                        folder_path: folder_path.clone(),
                        session_id: session_id.clone(),
                    },
                )
                .await
            {
                Ok(streams) => break Some(streams),
                Err(error) => last_error = error.to_string(),
            }
        };
        let Some((new_send, new_recv)) = reconnected else {
            let _ = tx.send(ChatEvent::Closed {
                message: last_error,
                missing: false,
            });
            break;
        };
        active_send = Some(new_send);
        recv = new_recv;
    }
}
