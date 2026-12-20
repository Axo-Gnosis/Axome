//! Local iroh connection to this computer's Axome service.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use axome_client::{
    local,
    transport::{RecvStream, SendStream},
    wire::read_stream_frame,
    RemoteClient, RemoteError,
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
use futures_util::StreamExt;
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

fn api_error(error: RemoteError) -> ApiError {
    match error {
        RemoteError::Wire(error) => error.into(),
        error => ApiError::Remote(error.to_string()),
    }
}

pub struct Backend {
    pub runtime: Runtime,
    pub client: Arc<RemoteClient>,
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
        op: impl AsyncFnOnce(&RemoteClient) -> Result<T, RemoteError>,
    ) -> Result<T, ApiError> {
        op(&self.client).await.map_err(api_error)
    }

    pub(crate) async fn in_folder<T>(
        &self,
        folder: &str,
        op: impl AsyncFnOnce(&RemoteClient, String) -> Result<T, RemoteError>,
    ) -> Result<T, ApiError> {
        op(&self.client, folder.to_owned()).await.map_err(api_error)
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
            .map_err(api_error)?;
        if let Some(previous) = previous {
            self.client
                .folder_release(previous.to_owned())
                .await
                .map_err(api_error)?;
        }
        Ok(())
    }

    pub(crate) async fn subscribe_host_events(&self) -> Result<mpsc::Receiver<HostNotice>> {
        let events = self.client.events().await?;
        let (tx, rx) = mpsc::channel(128);
        tokio::spawn(async move {
            tokio::pin!(events);
            while let Some(Ok(frame)) = events.next().await {
                let EventFrame::Host { event, .. } = frame else {
                    continue;
                };
                if let Some(notice) = map_host_event(event) {
                    if tx.send(notice).await.is_err() {
                        break;
                    }
                }
            }
        });
        Ok(rx)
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
                    folder_path,
                    session_id: session_id.clone(),
                },
            )
            .await?;
        let (tx, events) = mpsc::unbounded_channel();
        tokio::spawn(forward_chat(send, recv, tx));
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
}

// The service detaches when we drop the send half, including on snapshot timeout.
async fn forward_chat(
    _send: SendStream,
    mut recv: RecvStream,
    tx: mpsc::UnboundedSender<ChatEvent>,
) {
    loop {
        let frame = tokio::select! {
            _ = tx.closed() => break,
            frame = read_stream_frame::<ChatDown>(&mut recv) => frame,
        };
        let event = match frame {
            Ok(Ok(ChatDown::Event { event })) => *event,
            // A refused attach (folder gone, cannot route) ends the chat like a close.
            Ok(Ok(ChatDown::Closed { error }) | Err(error)) => ChatEvent::Closed {
                missing: matches!(
                    error,
                    axome_protocol::rpc::WireError::NotFound { .. }
                        | axome_protocol::rpc::WireError::FolderMissing { .. }
                ),
                message: ApiError::from(error).to_string(),
            },
            Err(error) => ChatEvent::Closed {
                message: error.to_string(),
                missing: false,
            },
        };
        let closed = matches!(event, ChatEvent::Closed { .. });
        if tx.send(event).is_err() || closed {
            break;
        }
    }
}
