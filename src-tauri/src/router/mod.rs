mod chats;
mod file_streams;
mod local;
mod lsp_streams;
mod ops;
pub mod remotes;
mod runs;
mod target;
mod worktrees;

pub use local::LocalServiceStatus;
pub use remotes::RemoteStatus;
pub use target::{reject_remote, Target};

use crate::host_events::{DesktopEvent, EventSink};
use crate::windows::document::WindowDocument;
use axome_client::{client::client_endpoint, Identity, RemoteError};
use axome_protocol::{
    chat::ChatEvent,
    errors::ApiError,
    local::HostDirs,
    rpc::{Reply, Request},
};
use chats::ChatAttachments;
use file_streams::FileStreams;
use lsp_streams::LspStreams;
use parking_lot::Mutex;
use remotes::{RemoteSlot, SettingsCache};
use runs::RunStreams;
use std::{
    collections::HashMap,
    sync::{atomic::AtomicBool, Arc, LazyLock},
};
use target::remote_error;
use tokio::sync::{watch, Mutex as AsyncMutex, OnceCell};

pub(crate) struct RouterInner {
    dirs: HostDirs,
    local_status: watch::Sender<LocalServiceStatus>,
    local_autostart_held: AtomicBool,
    events: EventSink<DesktopEvent>,
    remotes: Mutex<HashMap<String, Arc<RemoteSlot>>>,
    /// Bound on first remote use: QUIC needs a live runtime; setup has none.
    endpoint: LazyLock<quinn::Endpoint>,
    settings: SettingsCache,
    identity: OnceCell<Arc<Identity>>,
    remote_management: AsyncMutex<()>,
    file_streams: FileStreams,
    runs: RunStreams,
    lsp: LspStreams,
    chats: ChatAttachments,
}

#[derive(Clone)]
pub struct WorkspaceRouter {
    inner: Arc<RouterInner>,
}

impl WorkspaceRouter {
    pub fn new(dirs: HostDirs) -> Self {
        Self::with_events(dirs, Arc::new(|_| Ok(())))
    }

    pub fn with_events(dirs: HostDirs, events: EventSink<DesktopEvent>) -> Self {
        Self {
            inner: Arc::new(RouterInner {
                dirs,
                local_status: watch::Sender::new(LocalServiceStatus::Starting),
                local_autostart_held: AtomicBool::new(false),
                endpoint: LazyLock::new(client_endpoint),
                remotes: Mutex::new(HashMap::new()),
                settings: SettingsCache::default(),
                identity: OnceCell::new(),
                events,
                runs: RunStreams::new(),
                lsp: LspStreams::new(),
                chats: ChatAttachments::new(),
                remote_management: AsyncMutex::new(()),
                file_streams: FileStreams::new(),
            }),
        }
    }

    /// Use the session stream to preserve message order across sends.
    pub async fn lsp_send(&self, session_id: String, message_json: String) -> Result<(), ApiError> {
        self.inner.lsp.send(&session_id, message_json)
    }

    pub async fn chat_attach(
        &self,
        attach_id: String,
        folder_path: String,
        session_id: String,
        events: EventSink<ChatEvent>,
        owner: String,
    ) -> Result<(), ApiError> {
        let target = Target::parse(&folder_path)?;
        self.inner.chats.attach(
            Arc::downgrade(&self.inner),
            attach_id,
            owner,
            target.server().to_owned(),
            target.host_path().to_owned(),
            session_id,
            events,
        );
        Ok(())
    }

    pub async fn chat_detach(&self, attach_id: String) {
        self.inner.chats.detach(&attach_id);
    }

    pub fn server_for_run(&self, run_id: &str) -> Option<String> {
        self.inner.runs.server_for(run_id)
    }

    /// Force the same QUIC close path used by a real network loss.
    #[doc(hidden)]
    pub async fn close_remote_for_test(&self, server: &str) -> bool {
        let slot = self.inner.remotes.lock().get(server).cloned();
        let Some(slot) = slot else {
            return false;
        };
        let cached = slot.cached.lock().await;
        let Some(cached) = cached.as_ref() else {
            return false;
        };
        cached.client.close();
        true
    }

    /// Explicit folder claims are restored on reconnect; discovery and project
    /// metadata reads do not claim folders.
    pub async fn claim_folder(&self, folder_path: String) -> Result<(), ApiError> {
        let target = Target::parse(&folder_path)?;
        let server = target.server().to_owned();
        let path = Target::normalize_remote_path(target.host_path())?;
        let slot = self.inner.slot(&server);
        let router = self.clone();
        tokio::spawn(async move {
            let _restore = slot.claim_restore.lock().await;
            router.inner.remember_claim(&server, &path, None, false);
            router
                .call_reply(&server, Request::FolderClaim { folder_path: path })
                .await?
                .folder_claim()
                .map_err(ApiError::from)
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?
    }

    /// Window teardown retains its nonblocking policy. Checked worktree closure
    /// uses the awaited path below and propagates every daemon release failure.
    pub fn release_folder(&self, folder_path: &str) {
        let router = self.clone();
        let folder_path = folder_path.to_owned();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = router.release_folder_strict(folder_path).await {
                tracing::warn!(%error, "folder release failed");
            }
        });
    }

    pub async fn release_folder_strict(&self, folder_path: String) -> Result<(), ApiError> {
        let target = Target::parse(&folder_path)?;
        let server = target.server().to_owned();
        let path = Target::normalize_remote_path(target.host_path())?;
        let slot = self.inner.remotes.lock().get(&server).cloned();
        let Some(slot) = slot else {
            return Ok(());
        };
        let router = self.clone();
        tokio::spawn(async move {
            let _restore = slot.claim_restore.lock().await;
            slot.claims.lock().retain(|key, _| {
                key != &path
                    && Target::normalize_remote_path(key).ok().as_deref() != Some(path.as_str())
            });
            let client = router.inner.client(&server).await?;
            client
                .call(None, &Request::FolderRelease { folder_path: path })
                .await
                .map_err(|error| remote_error(&server, error))?
                .folder_release()
                .map_err(ApiError::from)?;
            Ok(())
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?
    }

    async fn call_reply(&self, server: &str, request: Request) -> Result<Reply, ApiError> {
        self.inner.call_reply(server, request).await
    }

    /// Release streams and PTY views owned by a closing window.
    pub fn release_window(&self, owner: &str) {
        self.release_window_streams(owner);
        self.inner.runs.release_owner(owner);
    }

    pub(crate) fn release_window_streams(&self, owner: &str) {
        self.release_watch_owner(owner);
        self.inner.file_streams.release_owner(owner);
        self.inner.lsp.release_owner(owner);
        self.inner.chats.release_owner(owner);
    }

    pub(crate) fn release_terminal_document(&self, window: &WindowDocument) {
        self.inner.runs.release_document(window);
    }

    /// This desktop's identity fingerprint, listed by paired servers.
    pub async fn client_fingerprint(&self) -> Result<String, ApiError> {
        Ok(self
            .inner
            .client_identity()
            .await?
            .fingerprint()
            .to_string())
    }
}

impl RouterInner {
    pub(crate) fn emit_run_status(&self, run_id: &str, state: &str) {
        let _ = (self.events)(DesktopEvent::RunStatus {
            run_id: run_id.into(),
            state: state.into(),
        });
    }

    async fn call_reply(
        self: &Arc<Self>,
        server: &str,
        request: Request,
    ) -> Result<Reply, ApiError> {
        let client = self.client(server).await?;
        let result = client.call(None, &request).await;
        match result {
            Ok(value) => return Ok(value),
            Err(error) if matches!(&error, RemoteError::Connection(_)) || client.is_closed() => {
                self.evict(server, &client).await
            }
            Err(error) => return Err(remote_error(server, error)),
        }

        let client = self.client(server).await?;
        let result = client.call(None, &request).await;
        if matches!(&result, Err(RemoteError::Connection(_))) || client.is_closed() {
            self.evict(server, &client).await;
        }
        result.map_err(|error| remote_error(server, error))
    }
}
