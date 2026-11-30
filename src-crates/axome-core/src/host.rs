use crate::errors::ApiError;
use crate::events::{deliver, EventSink, HostEvent};
use crate::services::completed_runs::{CompletedRun, RunIdentity};
use crate::services::folders::resolve_folder;
use crate::services::integrations::IntegrationService;
use crate::services::pty::{validate_dimensions, PtyReplay, PtyViewSubscriber, PtyWindow};
use crate::services::{
    axo::AxoService, db::DatabaseService, env::EnvironmentService,
    file_watcher::FileWatcherService, files::FileService, git::GitService,
    git_watcher::GitWatcherService, lsp::LspService, notes::NotesService, predict::PredictService,
    pty::PtyService, runs::RunCoordinator, session_index::SessionIndexService,
    settings_watcher::SettingsWatcherService, tasks::TaskService,
};
use crate::HostDirs;
use axome_protocol::server_config::Supervision;
use axome_protocol::{pty::PtyKind, rpc::PtyCursor};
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
}

impl HostOptions {
    pub fn new(dirs: HostDirs, db_file: &'static str) -> Self {
        Self {
            dirs,
            db_file,
            supervision: Supervision::default(),
            bun: None,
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
    pub tasks: TaskService,
    pub(crate) settings_watchers: SettingsWatcherService,
    pub file_watchers: FileWatcherService,
    pub(crate) git_watchers: GitWatcherService,
    pub(crate) session_index: Arc<SessionIndexService>,
    pub(crate) axo: Arc<AxoService>,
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
        let axo = AxoService::new(
            Arc::clone(&db),
            dirs.clone(),
            options.supervision,
            options.bun,
            Arc::clone(&events),
            Arc::clone(&notes),
        );
        let session_index =
            SessionIndexService::new(Arc::clone(&db), Arc::clone(&events), Arc::clone(&axo));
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
        Ok(Self {
            admission: Arc::new(tokio::sync::RwLock::new(())),
            db,
            pty: PtyService::with_live_change({
                let events = Arc::clone(&events);
                move || deliver(&events, HostEvent::ActiveWorkChanged)
            }),
            runs: RunCoordinator::default(),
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
            memory,
            predict,
            nix_eval_locks: Mutex::new(HashSet::new()),
            events,
            dirs,
        })
    }

    pub(crate) fn emit(&self, event: HostEvent) {
        deliver(&self.events, event);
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
                    let released = runs.release(&run_id);
                    self.forget_run(&run_id);
                    released
                });
                if released {
                    removed.insert(run_id);
                }
            }
            self.lsp
                .drain_roots(&roots, deadline)
                .map_err(ApiError::Internal)
        })();
        (removed, outcome)
    }

    /// A window leaves without stopping host-owned processes.
    pub fn release_window(&self, window: &PtyWindow) {
        self.pty.release_window(window);
        self.file_watchers.release_subscriber(window.label());
        self.lsp.kill_owner(window.label());
    }

    pub(crate) fn forget_run(&self, run_id: &str) {
        self.tasks.release_singleton_by_run_id(run_id);
    }

    /// Retire any run, including its discovery, singleton lease and transcript.
    pub fn discard_run(&self, run_id: &str) -> Result<(), ApiError> {
        self.runs.with_run(run_id, |runs| {
            self.pty.kill(run_id).map_err(ApiError::Pty)?;
            runs.release(run_id);
            self.forget_run(run_id);
            Ok(())
        })
    }

    pub fn pty_attach_view(
        &self,
        run_id: &str,
        folder_path: &str,
        kind: PtyKind,
        cols: u16,
        rows: u16,
        subscriber: PtyViewSubscriber,
    ) -> Result<u64, ApiError> {
        validate_dimensions(cols, rows).map_err(ApiError::InvalidArgument)?;
        let expected = RunIdentity {
            folder: resolve_folder(folder_path)?,
            kind,
        };
        self.runs.with_start(run_id, |runs| {
            runs.attach_view(run_id, &expected, &self.pty, &subscriber, cols, rows)
        })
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
        let expected = RunIdentity {
            folder: resolve_folder(folder_path)?,
            kind,
        };
        self.runs.with_start(run_id, |runs| {
            runs.check_attach(run_id, &expected, &self.pty)?;
            if let Some(end) = self.pty.cursor(run_id).map_err(ApiError::Pty)? {
                if cursor.output_offset > end.output_offset
                    || cursor.event_sequence > end.event_sequence
                {
                    return Err(ApiError::InvalidArgument(format!(
                        "PTY cursor is ahead of run {run_id}"
                    )));
                }
                match self.pty.attach_from(run_id, sink, cursor) {
                    Ok(token) => return Ok(PtyStreamAttachment::Live(token)),
                    Err(error) if self.pty.run_state(run_id).is_some() => {
                        return Err(ApiError::Pty(error))
                    }
                    Err(_) => {} // The run may have moved to its archive.
                }
            }
            let run = runs.archive(run_id, &expected)?;
            if cursor.output_offset > run.output_start + run.output.len() as u64
                || cursor.event_sequence > run.events.last().map_or(0, |(seq, _)| *seq)
            {
                return Err(ApiError::InvalidArgument(format!(
                    "PTY cursor is ahead of run {run_id}"
                )));
            }
            Ok(PtyStreamAttachment::Archived(run))
        })
    }

    pub fn settings_generation(&self) -> u64 {
        self.settings_watchers.generation()
    }

    /// Gracefully terminate local PTYs and language servers while detaching
    /// adopted runs whose backend owns their remote lifetime.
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

    pub fn configure_completed_runs(
        &self,
        store: Arc<crate::services::completed_runs::CompletedRunStore>,
    ) {
        self.runs.configure_completed_runs(store);
    }

    pub fn run_status(
        &self,
        run_id: &str,
    ) -> Result<axome_protocol::rpc::RunStatus, crate::errors::ApiError> {
        self.runs.status(run_id, &self.pty)
    }
}
