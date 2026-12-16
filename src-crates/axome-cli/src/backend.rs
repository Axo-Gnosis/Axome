//! In-process host operations for fullscreen and print clients.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use axome_core::{events::HostEvent, Host, HostDirs, HostOptions};
use axome_protocol::{
    axo::{
        AxoAccountUsage, AxoExtensionProblem, AxoExtensions, AxoLoginStarted, AxoLoginStatus,
        AxoProvidersPayload,
    },
    axo_settings::AxoSettings,
    chat::{
        ChatAnswer, ChatBlob, ChatChangeGroup, ChatChanges, ChatContextDetails, ChatEvent,
        ChatForkInfo, ChatJobOutput, ChatKeywordMatch, ChatLinkTarget, ChatLocalFiles,
        ChatModelCatalog, ChatNestedToolCall, ChatPart, ChatPlanThen, ChatServiceTier, ChatState,
        ChatThinking,
    },
    folder::SavedProject,
    git::{
        DiffFileContent, GitBrief, GitWorktreeCheckout, GitWorktreeList, GitWorktreeOp,
        GitWorktreeResult,
    },
    memory::{MemoryCaptureQuery, MemoryCaptureRun, MemoryStatus},
    nix_env::{NixDetection, NixEnvRecord},
    notes::{Note, NoteDeleted, NoteInput, NoteSaved},
    predict::PredictSuggestion,
    session::SessionIndexSnapshot,
    settings::{EffectiveSettingsPayload, MemorySettings, PredictSettings, SettingsFileResult},
};

use crate::tree::SessionTree;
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

/// Configuration for spinning up an in-process [`Backend`].
#[derive(Debug, Clone, Default)]
pub struct LocalBackendConfig {
    pub config_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub bun: Option<PathBuf>,
}

/// In-process [`Backend`] backed directly by [`axome_core::Host`].
#[derive(Clone)]
pub struct Backend {
    host: Arc<Host>,
    events_tx: broadcast::Sender<HostNotice>,
}

impl Backend {
    /// Creates an in-process Axome host sharing desktop Axome's directories and
    /// `axome.db` unless overridden. Must be called inside a Tokio runtime.
    pub fn new(config: LocalBackendConfig) -> Result<Self> {
        let mut dirs = HostDirs::from_env().map_err(|e| anyhow!(e))?;
        if let Some(config_dir) = config.config_dir {
            dirs.config = config_dir;
        }
        if let Some(data_dir) = config.data_dir {
            dirs.data = data_dir;
        }
        if let Some(cache_dir) = config.cache_dir {
            dirs.cache = cache_dir;
        }
        let mut options = HostOptions::new(dirs, "axome.db");
        options.bun = config.bun;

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

    async fn blocking<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<Host>) -> Result<T, axome_core::errors::ApiError> + Send + 'static,
    {
        let host = Arc::clone(&self.host);
        let result = tokio::task::spawn_blocking(move || f(host))
            .await
            .map_err(|err| anyhow!("backend task failed: {err}"))?;
        result.map_err(|err| anyhow!("{err}"))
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

    pub(crate) async fn chat_models(&self, folder: String) -> Result<ChatModelCatalog> {
        self.blocking(move |h| h.chat_models(folder)).await
    }

    pub(crate) async fn chat_create(
        &self,
        folder: String,
        model: String,
        thinking: ChatThinking,
        service_tier: ChatServiceTier,
    ) -> Result<String> {
        self.blocking(move |h| h.chat_create(folder, model, thinking, service_tier))
            .await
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
        self.blocking(move |h| h.chat_attach(folder, sid_attach, aid_attach, sink_attach))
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

    pub(crate) async fn chat_prompt(
        &self,
        folder: String,
        session_id: String,
        request_id: String,
        parts: Vec<ChatPart>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_prompt(folder, session_id, request_id, parts))
            .await
    }

    pub(crate) async fn chat_steer(
        &self,
        folder: String,
        session_id: String,
        parts: Vec<ChatPart>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_steer(folder, session_id, parts))
            .await
    }

    pub(crate) async fn chat_follow_up(
        &self,
        folder: String,
        session_id: String,
        parts: Vec<ChatPart>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_follow_up(folder, session_id, parts))
            .await
    }

    pub(crate) async fn chat_withdraw(
        &self,
        folder: String,
        session_id: String,
        submission_id: String,
    ) -> Result<Vec<ChatPart>> {
        self.blocking(move |h| h.chat_withdraw(folder, session_id, submission_id))
            .await
    }

    pub(crate) async fn chat_send_now(&self, folder: String, session_id: String) -> Result<()> {
        self.blocking(move |h| h.chat_send_now(folder, session_id))
            .await
    }

    pub(crate) async fn chat_abort(&self, folder: String, session_id: String) -> Result<()> {
        self.blocking(move |h| h.chat_abort(folder, session_id))
            .await
    }

    pub(crate) async fn chat_close(&self, session_id: String) -> Result<()> {
        self.blocking(move |h| h.chat_close(session_id)).await
    }

    pub(crate) async fn chat_resume(&self, folder: String, session_id: String) -> Result<()> {
        self.blocking(move |h| h.chat_resume(folder, session_id))
            .await
    }

    pub(crate) async fn chat_answer(
        &self,
        folder: String,
        session_id: String,
        call_id: String,
        answers: Vec<ChatAnswer>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_answer(folder, session_id, call_id, answers))
            .await
    }

    pub(crate) async fn chat_dismiss(
        &self,
        folder: String,
        session_id: String,
        call_id: String,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_dismiss(folder, session_id, call_id))
            .await
    }

    pub(crate) async fn chat_accept_result(
        &self,
        folder: String,
        session_id: String,
        call_id: String,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_accept_result(folder, session_id, call_id))
            .await
    }

    pub(crate) async fn chat_revise_result(
        &self,
        folder: String,
        session_id: String,
        call_id: String,
        feedback: String,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_revise_result(folder, session_id, call_id, feedback))
            .await
    }

    pub(crate) async fn chat_accept_plan(
        &self,
        folder: String,
        session_id: String,
        call_id: String,
        save_as: String,
        then: ChatPlanThen,
    ) -> Result<String> {
        self.blocking(move |h| h.chat_accept_plan(folder, session_id, call_id, save_as, then))
            .await
    }

    pub(crate) async fn chat_run_command(
        &self,
        folder: String,
        session_id: String,
        name: String,
        args: serde_json::Value,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_run_command(folder, session_id, name, args))
            .await
    }

    pub(crate) async fn chat_set_agent(
        &self,
        folder: String,
        session_id: String,
        agent: Option<String>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_set_agent(folder, session_id, agent))
            .await
    }

    pub(crate) async fn chat_set_mode(
        &self,
        folder: String,
        session_id: String,
        mode: Option<String>,
        parts: Vec<ChatPart>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_set_mode(folder, session_id, mode, parts))
            .await
    }

    pub(crate) async fn chat_set_title(
        &self,
        folder: String,
        session_id: String,
        title: Option<String>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_set_title(folder, session_id, title))
            .await
    }

    pub(crate) async fn chat_regenerate_title(
        &self,
        folder: String,
        session_id: String,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_regenerate_title(folder, session_id))
            .await
    }

    pub(crate) async fn chat_keyword_matches(
        &self,
        folder: String,
        session_id: String,
        texts: Vec<String>,
    ) -> Result<Vec<Vec<ChatKeywordMatch>>> {
        self.blocking(move |h| h.chat_keyword_matches(folder, session_id, texts))
            .await
    }

    pub(crate) async fn chat_navigate(
        &self,
        folder: String,
        session_id: String,
        entry_id: Option<String>,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_navigate(folder, session_id, entry_id))
            .await
    }

    pub(crate) async fn chat_select_branch(
        &self,
        folder: String,
        session_id: String,
        entry_id: String,
    ) -> Result<()> {
        self.blocking(move |h| h.chat_select_branch(folder, session_id, entry_id))
            .await
    }

    pub(crate) async fn chat_fork(
        &self,
        folder: String,
        session_id: String,
        entry_id: String,
    ) -> Result<ChatForkInfo> {
        self.blocking(move |h| h.chat_fork(folder, session_id, entry_id))
            .await
    }

    pub(crate) async fn chat_tree(&self, session_id: String) -> Result<Option<SessionTree>> {
        let data_dir = self.host.dirs.data.clone();
        tokio::task::spawn_blocking(move || crate::tree::load_local_tree(&data_dir, &session_id))
            .await
            .map_err(|err| anyhow!("tree task failed: {err}"))
    }

    pub(crate) async fn settings_get_effective(
        &self,
        folder: Option<String>,
    ) -> Result<EffectiveSettingsPayload> {
        self.blocking(move |h| h.settings_get_effective(folder))
            .await
    }

    pub(crate) async fn settings_set_axo(&self, patch: serde_json::Value) -> Result<AxoSettings> {
        self.blocking(move |h| h.settings_set_axo(patch)).await
    }

    pub(crate) async fn settings_set_memory(
        &self,
        settings: MemorySettings,
    ) -> Result<MemorySettings> {
        self.blocking(move |h| h.settings_set_memory(settings))
            .await
    }

    pub(crate) async fn settings_set_predict(
        &self,
        settings: PredictSettings,
    ) -> Result<PredictSettings> {
        self.blocking(move |h| h.settings_set_predict(settings))
            .await
    }

    pub(crate) async fn settings_create_global_file(&self) -> Result<SettingsFileResult> {
        self.blocking(move |h| h.settings_create_global_file())
            .await
    }

    pub(crate) async fn settings_open_folder_file(
        &self,
        folder: String,
    ) -> Result<SettingsFileResult> {
        self.blocking(move |h| h.settings_open_folder_file(folder))
            .await
    }

    pub(crate) async fn axo_create_models_file(&self) -> Result<SettingsFileResult> {
        self.blocking(move |h| h.axo_create_models_file()).await
    }

    pub(crate) async fn chat_background(
        &self,
        folder: String,
        session_id: String,
        call_id: String,
    ) -> Result<bool> {
        self.blocking(move |h| h.chat_background(folder, session_id, call_id))
            .await
    }

    pub(crate) async fn chat_kill_job(
        &self,
        folder: String,
        session_id: String,
        job_id: String,
    ) -> Result<bool> {
        self.blocking(move |h| h.chat_kill_job(folder, session_id, job_id))
            .await
    }

    pub(crate) async fn chat_resume_wakes(&self, folder: String, session_id: String) -> Result<()> {
        self.blocking(move |h| h.chat_resume_wakes(folder, session_id))
            .await
    }

    pub(crate) async fn chat_watch_job(
        &self,
        folder: String,
        session_id: String,
        attach_id: String,
        job_id: Option<String>,
    ) -> Result<Option<ChatJobOutput>> {
        self.blocking(move |h| h.chat_watch_job(folder, session_id, attach_id, job_id))
            .await
    }

    pub(crate) async fn chat_context_details(
        &self,
        folder: String,
        session_id: String,
    ) -> Result<ChatContextDetails> {
        self.blocking(move |h| h.chat_context_details(folder, session_id))
            .await
    }

    pub(crate) async fn chat_local_files(
        &self,
        folder: String,
        session_id: String,
    ) -> Result<ChatLocalFiles> {
        self.blocking(move |h| h.chat_local_files(folder, session_id))
            .await
    }

    pub(crate) async fn chat_resolve_link(
        &self,
        folder: String,
        session_id: String,
        url: String,
    ) -> Result<ChatLinkTarget> {
        self.blocking(move |h| h.chat_resolve_link(folder, session_id, url))
            .await
    }

    pub(crate) async fn chat_changes(
        &self,
        folder: String,
        session_id: String,
        groups: Vec<ChatChangeGroup>,
    ) -> Result<ChatChanges> {
        self.blocking(move |h| h.chat_changes(folder, session_id, groups))
            .await
    }

    pub(crate) async fn chat_change_diff(
        &self,
        folder: String,
        before: Option<ChatBlob>,
        after: Option<ChatBlob>,
    ) -> Result<DiffFileContent> {
        self.blocking(move |h| h.chat_change_diff(folder, before, after))
            .await
    }

    pub(crate) async fn chat_nested_calls(
        &self,
        folder: String,
        session_id: String,
        root_call_id: String,
    ) -> Result<Vec<ChatNestedToolCall>> {
        self.blocking(move |h| h.chat_nested_calls(folder, session_id, root_call_id))
            .await
    }

    pub(crate) async fn axo_providers(
        &self,
        scope_folder: Option<String>,
    ) -> Result<AxoProvidersPayload> {
        self.blocking(move |h| h.axo_providers(scope_folder)).await
    }

    pub(crate) async fn axo_provider_set_key(
        &self,
        provider: String,
        key: String,
        scope_folder: Option<String>,
    ) -> Result<()> {
        self.blocking(move |h| h.axo_provider_set_key(provider, key, scope_folder))
            .await
    }

    pub(crate) async fn axo_provider_remove(
        &self,
        provider: String,
        scope_folder: Option<String>,
    ) -> Result<()> {
        self.blocking(move |h| h.axo_provider_remove(provider, scope_folder))
            .await
    }

    pub(crate) async fn axo_models_refresh(&self) -> Result<()> {
        self.blocking(move |h| h.axo_models_refresh()).await
    }

    pub(crate) async fn axo_usage(&self) -> Result<BTreeMap<String, AxoAccountUsage>> {
        self.blocking(move |h| h.axo_usage()).await
    }

    pub(crate) async fn axo_usage_refresh(&self) -> Result<BTreeMap<String, String>> {
        self.blocking(move |h| h.axo_usage_refresh(None)).await
    }

    pub(crate) async fn axo_login_start(
        &self,
        provider: String,
        scope_folder: Option<String>,
    ) -> Result<AxoLoginStarted> {
        self.blocking(move |h| h.axo_login_start(provider, scope_folder))
            .await
    }

    pub(crate) async fn axo_login_submit(
        &self,
        login_id: String,
        question_id: u32,
        answer: String,
    ) -> Result<()> {
        self.blocking(move |h| h.axo_login_submit(login_id, question_id, answer))
            .await
    }

    pub(crate) async fn axo_login_status(&self, login_id: String) -> Result<AxoLoginStatus> {
        self.blocking(move |h| h.axo_login_status(login_id)).await
    }

    pub(crate) async fn axo_login_cancel(&self, login_id: String) -> Result<()> {
        self.blocking(move |h| h.axo_login_cancel(login_id)).await
    }

    pub(crate) async fn axo_extensions_get(
        &self,
        scope_folder: Option<String>,
    ) -> Result<AxoExtensions> {
        self.blocking(move |h| h.axo_extensions_get(scope_folder))
            .await
    }

    pub(crate) async fn axo_extension_retry(
        &self,
        id: String,
        scope_folder: Option<String>,
    ) -> Result<()> {
        self.blocking(move |h| h.axo_extension_retry(id, scope_folder))
            .await
    }

    pub(crate) async fn axo_extension_reload(
        &self,
        id: String,
        scope_folder: Option<String>,
    ) -> Result<()> {
        self.blocking(move |h| h.axo_extension_reload(id, scope_folder))
            .await
    }

    pub(crate) async fn session_index_get(&self, folder: String) -> Result<SessionIndexSnapshot> {
        self.blocking(move |h| h.session_index_get(folder)).await
    }

    pub(crate) async fn session_index_refresh(
        &self,
        folder: String,
    ) -> Result<SessionIndexSnapshot> {
        self.blocking(move |h| h.session_index_refresh(folder))
            .await
    }

    pub(crate) async fn session_index_set_archived(
        &self,
        folder: String,
        session_id: String,
        archived: bool,
    ) -> Result<SessionIndexSnapshot> {
        self.blocking(move |h| h.session_index_set_archived(folder, session_id, archived))
            .await
    }

    pub(crate) async fn session_index_set_pinned(
        &self,
        folder: String,
        session_id: String,
        pinned: bool,
    ) -> Result<SessionIndexSnapshot> {
        self.blocking(move |h| h.session_index_set_pinned(folder, session_id, pinned))
            .await
    }

    pub(crate) async fn projects_list(&self) -> Result<Vec<SavedProject>> {
        self.blocking(move |h| h.projects_list()).await
    }

    pub(crate) async fn project_touch(&self, folder: String) -> Result<Vec<SavedProject>> {
        self.blocking(move |h| h.project_touch(folder)).await
    }

    pub(crate) async fn memory_status(&self) -> Result<MemoryStatus> {
        self.blocking(move |h| h.memory_status()).await
    }

    pub(crate) async fn memory_captures(
        &self,
        query: MemoryCaptureQuery,
    ) -> Result<Vec<MemoryCaptureRun>> {
        self.blocking(move |h| h.memory_captures(query)).await
    }

    pub(crate) async fn memory_capture_revert(&self, fact_id: i64) -> Result<MemoryCaptureRun> {
        self.blocking(move |h| h.memory_capture_revert(fact_id))
            .await
    }

    pub(crate) async fn memory_folder(&self, folder: String) -> Result<Option<String>> {
        self.blocking(move |h| h.memory_folder(folder)).await
    }

    pub(crate) async fn predict_complete(
        &self,
        before: String,
        after: String,
    ) -> Result<Option<PredictSuggestion>> {
        self.blocking(move |h| h.predict_complete(before, after))
            .await
    }

    pub(crate) async fn nix_detect(&self, folder: String) -> Result<NixDetection> {
        self.blocking(move |h| h.nix_detect(folder)).await
    }

    pub(crate) async fn nix_select(
        &self,
        folder: String,
        nix_file: String,
    ) -> Result<NixEnvRecord> {
        self.blocking(move |h| h.nix_select(folder, nix_file)).await
    }

    pub(crate) async fn nix_evaluate(&self, folder: String) -> Result<NixEnvRecord> {
        self.blocking(move |h| h.nix_evaluate(folder)).await
    }

    pub(crate) async fn nix_clear(&self, folder: String) -> Result<()> {
        self.blocking(move |h| h.nix_clear(folder)).await
    }

    pub(crate) async fn folder_env(&self, folder: String) -> Result<HashMap<String, String>> {
        let host = Arc::clone(&self.host);
        tokio::task::spawn_blocking(move || host.folder_env(Path::new(&folder)))
            .await
            .map_err(|err| anyhow!("env task failed: {err}"))
    }

    pub(crate) async fn notes_list(&self, folder: String) -> Result<Vec<Note>> {
        self.blocking(move |h| h.notes_list(folder)).await
    }

    pub(crate) async fn notes_save(&self, folder: String, input: NoteInput) -> Result<NoteSaved> {
        self.blocking(move |h| h.notes_save(folder, input)).await
    }

    pub(crate) async fn notes_archive(
        &self,
        folder: String,
        id: String,
        archived: bool,
    ) -> Result<()> {
        self.blocking(move |h| h.notes_archive(folder, id, archived))
            .await
    }

    pub(crate) async fn notes_delete(&self, folder: String, id: String) -> Result<NoteDeleted> {
        self.blocking(move |h| h.notes_delete(folder, id)).await
    }

    pub(crate) async fn git_get_brief(&self, folder: String) -> Result<GitBrief> {
        self.blocking(move |h| h.git_get_brief(folder)).await
    }

    pub(crate) async fn git_worktree_list(&self, folder: String) -> Result<GitWorktreeList> {
        self.blocking(move |h| h.git_worktree_list(&folder)).await
    }

    pub(crate) async fn git_worktree_default_path(
        &self,
        folder: String,
        checkout: GitWorktreeCheckout,
        root: Option<String>,
    ) -> Result<String> {
        self.blocking(move |h| h.git_worktree_default_path(&folder, checkout, root))
            .await
    }

    pub(crate) async fn git_worktree(
        &self,
        folder: String,
        op: GitWorktreeOp,
    ) -> Result<GitWorktreeResult> {
        self.blocking(move |h| h.git_worktree(&folder, op)).await
    }

    pub(crate) async fn shutdown(&self) {
        let host = Arc::clone(&self.host);
        let _ = tokio::task::spawn_blocking(move || host.shutdown()).await;
    }
}
