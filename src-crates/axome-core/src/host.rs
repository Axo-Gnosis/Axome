use crate::errors::ApiError;
use crate::events::{deliver, EventSink, HostEvent};
use crate::services::completed_runs::{CompletedRun, CompletedRunStore};
use crate::services::integrations::IntegrationService;
use crate::services::{
    axo::AxoService,
    browser_kit::BrowserThemeStore,
    db::DatabaseService,
    env::EnvironmentService,
    file_watcher::FileWatcherService,
    files::FileService,
    git::GitService,
    git_watcher::GitWatcherService,
    lsp::LspService,
    notes::NotesService,
    predict::PredictService,
    pty::PtyService,
    runs::RunCoordinator,
    session_index::SessionIndexService,
    settings_watcher::SettingsWatcherService,
    share::{NoopShareBackend, ShareBackend, ShareService},
    tasks::TaskService,
};
use crate::HostDirs;
use axome_protocol::server_config::Supervision;
use axome_protocol::{
    pty::{PtyKind, PtyReplay},
    rpc::PtyCursor,
};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub enum PtyStreamAttachment {
    Live(u64),
    Archived(CompletedRun),
}

pub struct HostOptions {
    pub dirs: HostDirs,
    pub db_file: &'static str,
    pub supervision: Supervision,
    pub bun: Option<PathBuf>,
    /// Transcripts of finished runs are bounded by both count and age: a host
    /// that ran hundreds of tasks today must not fill its disk either way.
    pub completed_runs_kept: usize,
    pub completed_run_age: chrono::Duration,
    pub share_backend: Arc<dyn ShareBackend>,
}

impl HostOptions {
    pub fn new(dirs: HostDirs, db_file: &'static str) -> Self {
        Self {
            dirs,
            db_file,
            supervision: Supervision::default(),
            bun: None,
            completed_runs_kept: 200,
            completed_run_age: chrono::Duration::days(7),
            share_backend: Arc::new(NoopShareBackend),
        }
    }
}

/// Services and workflows executing on one development host. The embedding
/// application supplies storage location, event delivery and lifetime policy.
pub struct Host {
    pub dirs: HostDirs,
    // ponytail: host-wide destructive-operation gate; shard by affected roots if contention matters
    pub admission: Arc<tokio::sync::RwLock<()>>,
    pub db: Arc<DatabaseService>,
    pub pty: PtyService,
    pub(crate) runs: RunCoordinator,
    pub(crate) git: Arc<GitService>,
    pub(crate) files: FileService,
    pub(crate) lsp: LspService,
    pub(crate) tasks: TaskService,
    pub(crate) settings_watchers: SettingsWatcherService,
    pub file_watchers: FileWatcherService,
    pub(crate) git_watchers: GitWatcherService,
    pub(crate) session_index: Arc<SessionIndexService>,
    pub(crate) axo: Arc<AxoService>,
    pub(crate) browser: Arc<axome_browser::BrowserService>,
    pub(crate) browser_kit: Arc<BrowserThemeStore>,
    pub(crate) share: Arc<ShareService>,
    pub(crate) memory: Arc<crate::services::memory::MemoryService>,
    pub(crate) notes: Arc<NotesService>,
    pub(crate) predict: Arc<PredictService>,
    pub(crate) nix_eval_locks: Mutex<HashSet<String>>,
    pub(crate) events: EventSink<HostEvent>,
}

impl Host {
    /// Creates services; nothing here needs the caller's Tokio runtime yet.
    pub fn new(options: HostOptions, events: EventSink<HostEvent>) -> Result<Self, anyhow::Error> {
        let dirs = options.dirs;
        IntegrationService::set_installed_dir(dirs.data.join("integrations"));
        let db = Arc::new(DatabaseService::new(dirs.data.join(options.db_file))?);
        let git = Arc::new(GitService::new());
        EnvironmentService::current();
        let notes = NotesService::new(Arc::clone(&events));
        let browser_kit = Arc::new(BrowserThemeStore::new());
        let browser = Arc::new(axome_browser::BrowserService::new_with_hooks(
            axome_browser::BrowserHooks {
                local_init_script: Some(browser_kit.build_init_script()),
                local_apply_script: Some(Arc::from(
                    browser_kit
                        .build_apply_script(axome_protocol::browser::BrowserColorScheme::Auto),
                )),
            },
        ));
        let share = Arc::new(ShareService::new(
            options.share_backend,
            dirs.clone(),
            Arc::clone(&browser_kit),
            Arc::clone(&events),
        ));
        let axo = AxoService::new(
            Arc::clone(&db),
            dirs.clone(),
            options.supervision,
            options.bun,
            Arc::clone(&events),
            Arc::clone(&notes),
            Arc::clone(&browser),
            Arc::clone(&share),
        );
        let admission = Arc::new(tokio::sync::RwLock::new(()));
        let session_index = SessionIndexService::new(
            Arc::clone(&db),
            Arc::clone(&events),
            Arc::clone(&axo),
            Arc::clone(&admission),
        );
        axo.bind_index(&session_index);
        let on_models_file: Arc<dyn Fn() + Send + Sync> = {
            let axo = Arc::downgrade(&axo);
            Arc::new(move || {
                if let Some(axo) = axo.upgrade() {
                    axo.models_file_changed()
                }
            })
        };
        let memory = Arc::clone(&axo.memory);
        let predict = PredictService::new(dirs.clone());
        let on_global_settings: Arc<dyn Fn() + Send + Sync> = {
            let memory = Arc::downgrade(&memory);
            let predict = Arc::downgrade(&predict);
            let axo = Arc::downgrade(&axo);
            Arc::new(move || {
                if let Some(memory) = memory.upgrade() {
                    memory.refresh(false);
                }
                if let Some(predict) = predict.upgrade() {
                    predict.refresh();
                }
                if let Some(axo) = axo.upgrade() {
                    axo.global_settings_changed();
                }
            })
        };
        let runs = RunCoordinator::new(Arc::new(CompletedRunStore::new(
            Arc::clone(&db),
            options.completed_runs_kept,
            options.completed_run_age,
        )));
        Ok(Self {
            admission,
            db,
            pty: PtyService::with_live_change({
                let events = Arc::clone(&events);
                move || deliver(&events, HostEvent::ActiveWorkChanged)
            }),
            runs,
            git: Arc::clone(&git),
            files: FileService::default(),
            lsp: LspService::new(),
            tasks: TaskService::new(),
            settings_watchers: SettingsWatcherService::new(
                Arc::clone(&events),
                dirs.clone(),
                on_models_file,
                on_global_settings,
            ),
            file_watchers: FileWatcherService::new(),
            git_watchers: GitWatcherService::new(git),
            session_index,
            notes,
            axo,
            browser,
            browser_kit,
            share,
            memory,
            predict,
            nix_eval_locks: Mutex::new(HashSet::new()),
            events,
            dirs,
        })
    }

    pub fn notify_share_hosts_changed(&self) {
        self.axo.refresh_share_registrations();
    }

    pub(crate) fn emit(&self, event: HostEvent) {
        deliver(&self.events, event);
    }

    pub fn retain_folder(&self, folder: &Path) {
        self.axo.retain_extension_scope(folder);
    }

    /// The caller releases ownership before evicting a folder's shared resources.
    pub fn release_folder(&self, folder: &Path) {
        self.settings_watchers.stop(folder);
        self.git_watchers.stop(folder);
        self.files.evict(folder);
        self.notes.evict(folder);
        self.tasks.stop(folder);
        self.git.evict(folder);
        self.axo.release_extension_scope(folder);
        let root = std::fs::canonicalize(folder)
            .unwrap_or_else(|_| folder.to_path_buf())
            .to_string_lossy()
            .into_owned();
        let browser = Arc::clone(&self.browser);
        self.axo.spawn_background(async move {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            browser.close_scopes_under(&[root], deadline).await;
        });
    }

    /// Called only under exclusive admission after all affected ownership claims
    /// have been released. Active and already-stopping children must be reaped
    /// before a worktree can be removed or its changes migrated. The returned
    /// IDs reflect actual removal, even when a subsequent drain step fails.
    pub fn drain_worktree_roots(
        &self,
        roots: &[String],
    ) -> (HashSet<String>, Result<(), ApiError>) {
        let mut removed = HashSet::new();
        let outcome = (|| {
            let roots = roots
                .iter()
                .map(|root| std::fs::canonicalize(root).map_err(ApiError::from))
                .collect::<Result<Vec<_>, _>>()?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let (pty_removed, outcome) = self.pty.drain_roots(&roots, deadline);
            removed.extend(pty_removed);
            outcome.map_err(ApiError::Pty)?;

            for run_id in self.runs.ids_in_roots(&roots)? {
                let released = self.runs.with_run(&run_id, |runs| {
                    let released = runs.release(&run_id)?;
                    self.forget_run(&run_id);
                    Ok::<_, ApiError>(released)
                })?;
                if released {
                    removed.insert(run_id);
                }
            }
            let root_strings: Vec<String> = roots
                .iter()
                .map(|r| r.to_string_lossy().into_owned())
                .collect();
            let _ = self
                .axo
                .block_on(self.browser.close_scopes_under(&root_strings, deadline));
            self.lsp
                .drain_roots(&roots, deadline)
                .map_err(ApiError::Internal)
        })();
        (removed, outcome)
    }

    pub(crate) fn forget_run(&self, run_id: &str) {
        self.tasks.release_singleton_by_run_id(run_id);
    }

    /// Resolve verified live or archived replay under the same gate as launch and stop.
    pub fn pty_attach_stream(
        &self,
        run_id: &str,
        folder_path: &str,
        kind: PtyKind,
        sink: EventSink<PtyReplay>,
        cursor: PtyCursor,
    ) -> Result<PtyStreamAttachment, ApiError> {
        self.runs.with_start(run_id, |runs| {
            let expected = runs.replay_or_close_identity(run_id, folder_path, kind, &self.pty)?;
            runs.check_attach(run_id, &expected, &self.pty)?;
            if self.pty.run_state(run_id).is_some() {
                match self.pty.attach_from(run_id, sink, cursor) {
                    Ok(token) => return Ok(PtyStreamAttachment::Live(token)),
                    Err(error) if self.pty.run_state(run_id).is_some() => {
                        return Err(ApiError::Pty(error))
                    }
                    Err(_) => {} // The run may have moved to its archive.
                }
            }
            Ok(PtyStreamAttachment::Archived(
                runs.archive(run_id, &expected)?,
            ))
        })
    }

    pub(crate) fn settings_generation(&self) -> u64 {
        self.settings_watchers.generation()
    }

    /// Shut down the service and stop its PTYs and language servers.
    pub fn shutdown(&self) -> (usize, usize) {
        self.predict.shutdown();
        self.session_index.shutdown();
        self.axo.shutdown();
        let pty_cleaned = self.runs.with_exclusive(|runs| {
            let cleaned = self.pty.kill_all();
            runs.clear();
            cleaned
        });
        let lsp_cleaned = self.lsp.kill_all();
        (pty_cleaned, lsp_cleaned)
    }

    pub fn run_status(
        &self,
        run_id: &str,
    ) -> Result<axome_protocol::rpc::RunStatus, crate::errors::ApiError> {
        self.runs.status(run_id, &self.pty)
    }
}
