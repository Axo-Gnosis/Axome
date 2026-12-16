//! In-process host operations for fullscreen and print clients.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use axome_core::{errors::ApiError, events::HostEvent, Host, HostOptions};
use axome_protocol::{
    axo::AxoExtensionProblem,
    chat::{ChatEvent, ChatState},
    memory::MemoryCaptureRun,
};

use tokio::sync::{broadcast, mpsc};

/// Lightweight, cloneable host notifications broadcast to the CLI event loop.
#[derive(Debug, Clone)]
pub enum HostNotice {
    ModelsChanged,
    UsageChanged,
    ExtensionsChanged,
    SessionsChanged,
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
    detach: Option<Box<dyn FnOnce() + Send>>,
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
    use std::sync::atomic::{AtomicBool, Ordering};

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
            detach: None,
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
            let (tx, events) = mpsc::unbounded_channel();
            let has_message = matches!(
                event,
                Some(ChatEvent::Closed { .. } | ChatEvent::Error { .. })
            );
            if let Some(event) = event {
                tx.send(event).unwrap();
            } else {
                drop(tx);
            }
            let detached = Arc::new(AtomicBool::new(false));
            let flag = detached.clone();
            let sub = ChatSubscription {
                attach_id: "a".into(),
                events,
                detach: Some(Box::new(move || flag.store(true, Ordering::SeqCst))),
            };
            let err = sub.initialize("other").await.err().unwrap();
            if has_message {
                assert_eq!(err.to_string(), "gone");
            }
            assert!(detached.load(Ordering::SeqCst));
        }
    }
}

impl Drop for ChatSubscription {
    fn drop(&mut self) {
        if let Some(detach) = self.detach.take() {
            detach();
        }
    }
}

/// In-process [`Backend`] backed directly by [`axome_core::Host`].
#[derive(Clone)]
pub struct Backend {
    host: Arc<Host>,
    events_tx: broadcast::Sender<HostNotice>,
}

impl Backend {
    /// Creates an in-process Axome host from resolved options. Must be called
    /// inside a Tokio runtime.
    pub fn new(options: HostOptions) -> Result<Self> {
        let (events_tx, _) = broadcast::channel(128);
        let tx = events_tx.clone();
        let host = Arc::new(Host::new(
            options,
            Arc::new(move |event| {
                if let Some(notice) = map_host_event(event) {
                    let _ = tx.send(notice);
                }
                Ok(())
            }),
        )?);
        Ok(Self { host, events_tx })
    }

    /// Axome config directory the host resolved (overrides already applied).
    pub(crate) fn config_dir(&self) -> &Path {
        &self.host.dirs.config
    }

    /// Runs a synchronous host operation on the blocking pool. The returned
    /// future owns everything it needs, so callers may keep mutating state.
    pub(crate) fn call<T, F>(&self, f: F) -> impl Future<Output = Result<T>>
    where
        T: Send + 'static,
        F: FnOnce(&Host) -> Result<T, ApiError> + Send + 'static,
    {
        let host = Arc::clone(&self.host);
        async move {
            tokio::task::spawn_blocking(move || f(&host))
                .await
                .map_err(|err| anyhow!("backend task failed: {err}"))?
                .map_err(anyhow::Error::from)
        }
    }

    /// [`Self::call`] for folder-scoped operations: owns `folder` before
    /// spawning and hands it to `f`.
    pub(crate) fn in_folder<T, F>(&self, folder: &str, f: F) -> impl Future<Output = Result<T>>
    where
        T: Send + 'static,
        F: FnOnce(&Host, String) -> Result<T, ApiError> + Send + 'static,
    {
        let folder = folder.to_owned();
        self.call(move |host| f(host, folder))
    }
}

fn map_host_event(event: HostEvent) -> Option<HostNotice> {
    match event {
        HostEvent::ModelsChanged => Some(HostNotice::ModelsChanged),
        HostEvent::UsageChanged => Some(HostNotice::UsageChanged),
        HostEvent::ExtensionsChanged => Some(HostNotice::ExtensionsChanged),
        HostEvent::SessionsChanged(_) => Some(HostNotice::SessionsChanged),
        HostEvent::NotesChanged(_) => Some(HostNotice::NotesChanged),
        HostEvent::NixChanged(_) => Some(HostNotice::NixChanged),
        HostEvent::SettingsChanged(_) => Some(HostNotice::SettingsChanged),
        HostEvent::MemoryCaptureChanged(ev) => Some(HostNotice::MemoryCaptureChanged(ev.capture)),
        HostEvent::ExtensionStopped { id, problem, .. } => {
            Some(HostNotice::ExtensionStopped { id, problem })
        }
        _ => None,
    }
}

impl Backend {
    pub(crate) fn subscribe_host_events(&self) -> broadcast::Receiver<HostNotice> {
        self.events_tx.subscribe()
    }

    pub(crate) async fn chat_attach(
        &self,
        folder: String,
        session_id: String,
    ) -> Result<(Box<ChatState>, ChatSubscription)> {
        let attach_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::unbounded_channel();
        let sink: axome_core::events::EventSink<ChatEvent> = Arc::new(move |event| {
            tx.send(event)
                .map_err(|_| "chat subscriber closed".to_owned())
        });
        let sid_attach = session_id.clone();
        let aid_attach = attach_id.clone();
        let sink_attach = Arc::clone(&sink);
        self.call(move |h| h.chat_attach(folder, sid_attach, aid_attach, sink_attach))
            .await?;

        let host_drop = Arc::clone(&self.host);
        let sid_drop = session_id.clone();
        let aid_drop = attach_id.clone();
        ChatSubscription {
            attach_id,
            events: rx,
            detach: Some(Box::new(move || {
                host_drop.chat_detach_sink(&sid_drop, &aid_drop, &sink);
            })),
        }
        .initialize(&session_id)
        .await
    }

    pub(crate) async fn folder_env(&self, folder: String) -> Result<HashMap<String, String>> {
        let host = Arc::clone(&self.host);
        tokio::task::spawn_blocking(move || host.folder_env(Path::new(&folder)))
            .await
            .map_err(|err| anyhow!("env task failed: {err}"))
    }

    pub(crate) async fn shutdown(&self) {
        let host = Arc::clone(&self.host);
        let _ = tokio::task::spawn_blocking(move || host.shutdown()).await;
    }
}
