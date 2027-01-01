mod agy;
mod board;
mod bundled;
mod changes;
mod commands;
pub(crate) mod config;
mod convert;
mod engine;
mod env;
pub(crate) mod extensions;
pub(crate) mod history;
mod live;
mod login;
mod pi;
mod plan;
pub(crate) mod policy;
pub(crate) mod providers;
#[cfg(test)]
mod tests;
mod title;
pub(crate) mod tree;
mod web;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    future::Future,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock, Weak,
    },
    time::{Duration, SystemTime},
};

use crate::{HostDirs, SUPERVISOR_ROUTE};
use axo::store::{Entry, EntryId, JsonlStore, SessionStore};
use axo::{Axo, ProjectAccess, RecoveryPolicy, SessionOptions};
use axo_ai::{FileCredentialStore, ServiceTier, ThinkingLevel};
use axome_protocol::axo::AxoKeywordInfo;
use axome_protocol::axo_settings::{AxoModelPolicy, AxoSettings};
use axome_protocol::chat::*;
use axome_protocol::memory::MemoryCaptureTrigger;
use axome_protocol::server_config::Supervision;
use axome_protocol::session::ChatCopied;
use config::HostSettings;
use engine::Engine;
use extensions::{ExtensionOwner, ExtensionState, ProviderExtensionOrigin, SessionExtensions};
use parking_lot::Mutex;
use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::{
    errors::ApiError,
    events::{deliver, EventSink, HostEvent},
    services::{db::DatabaseService, notes::NotesService, session_index::SessionIndexService},
};
use live::LiveSession;

/// Where a session's stored data is read from: the live session, or its closed file.
enum SessionTarget {
    Live(Arc<LiveSession>),
    Closed(Arc<Axo>, PathBuf),
}

fn model_choice_key(
    choice: &axo::TargetChoice,
) -> (
    Option<(&str, &str)>,
    Option<ThinkingLevel>,
    Option<ServiceTier>,
) {
    (
        choice
            .target
            .as_ref()
            .map(|target| (target.provider(), target.id())),
        choice.thinking,
        choice.tier,
    )
}

/// The axo settings `ConfigSource::user` loads from this global `axo` section.
fn user_settings(settings: &AxoSettings) -> Result<axo::Settings, ApiError> {
    let mut value =
        serde_json::to_value(settings).map_err(|error| ApiError::Internal(error.to_string()))?;
    config::prepare_user_settings(&mut value);
    serde_json::from_value(value).map_err(|error| ApiError::InvalidArgument(error.to_string()))
}

/// A session's scheme table, borrowed from the live session or built for a closed one.
enum SessionSchemes {
    Live(Arc<LiveSession>),
    Closed(axo::Schemes),
}

impl SessionSchemes {
    fn get(&self) -> &axo::Schemes {
        match self {
            Self::Live(live) => live.session.schemes(),
            Self::Closed(schemes) => schemes,
        }
    }
}

pub(crate) struct AxoService {
    this: Weak<Self>,
    db: Arc<DatabaseService>,
    runtime: OnceLock<Handle>,
    dirs: HostDirs,
    bun: Option<PathBuf>,
    supervision: Supervision,
    events: EventSink<HostEvent>,
    /// The session store the engine writes through. History listing reads it directly, so
    /// listing never builds the engine; one store keeps one scan cache.
    store: Arc<JsonlStore>,
    /// The engine, once built; never replaced.
    built: OnceLock<Arc<Engine>>,
    /// Registry bookkeeping, locked only for short synchronous steps.
    slot: Mutex<EngineSlot>,
    /// The host reconciliation gate: one pass at a time builds the engine or applies a global
    /// settings snapshot (policy, extension enablement, pi, registry reload). Acquired before
    /// reading settings, so queued work applies the latest; never under the settings lock,
    /// an extension guard or `slot`.
    gate: tokio::sync::Mutex<()>,
    credentials: Arc<FileCredentialStore>,
    web: Arc<web::WebTools>,
    pub(crate) browser: Arc<axome_browser::BrowserService>,
    pub(crate) memory: Arc<crate::services::memory::MemoryService>,
    notes: Arc<NotesService>,
    share: Arc<crate::services::share::ShareService>,
    login: tokio::sync::Mutex<Option<login::Login>>,
    sessions: Mutex<HashMap<String, Arc<LiveSession>>>,
    scope_release_deferred: Mutex<HashSet<PathBuf>>,
    // Lock after `sessions`, before the live relay. Attach, detach and resume hold both
    // registries across state transitions; a pending snapshot only needs the second lock.
    readonly_subscribers: Mutex<HashMap<String, Vec<ReadonlySubscriber>>>,
    // Lock after `sessions`. Holds both live and read-only Board rooms per root.
    board_rooms: Mutex<HashMap<String, board::BoardRoom>>,
    // Reopening must wait for the retiring Session to release its file lock.
    retiring: Mutex<HashMap<String, RetiringSlot>>,
    // Lock order: `opening` (per-id; child before root when loading a child's root)
    // -> `engine.extensions.mutation` -> `sessions` -> `readonly_subscribers` / `board_rooms`.
    // `opening_folders` and `scope_release_deferred` are leaf mutexes; never hold them across awaits.
    opening: Mutex<HashMap<String, OpeningEntry>>,
    opening_folders: Mutex<HashMap<PathBuf, usize>>,
    index: OnceLock<Weak<SessionIndexService>>,
    closed: AtomicBool,
}

struct OpeningEntry {
    gate: Arc<tokio::sync::Mutex<()>>,
    waiters: usize,
}

struct OpeningGuard<'a> {
    service: &'a AxoService,
    id: String,
    _guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for OpeningGuard<'_> {
    fn drop(&mut self) {
        // Release the async mutex before pruning so waiters already incremented `waiters`.
        drop(self._guard.take());
        let mut opening = self.service.opening.lock();
        if let Some(entry) = opening.get_mut(&self.id) {
            entry.waiters -= 1;
            if entry.waiters == 0 {
                opening.remove(&self.id);
            }
        }
    }
}

struct OpeningFolderGuard<'a> {
    service: &'a AxoService,
    folder: PathBuf,
}

impl Drop for OpeningFolderGuard<'_> {
    fn drop(&mut self) {
        let last = {
            let mut opening = self.service.opening_folders.lock();
            match opening.get_mut(&self.folder) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                Some(_) => {
                    opening.remove(&self.folder);
                    true
                }
                None => false,
            }
        };
        if !last
            || !self
                .service
                .scope_release_deferred
                .lock()
                .contains(&self.folder)
        {
            return;
        }
        let has_root = self
            .service
            .sessions
            .lock()
            .values()
            .any(|live| live.root_id.is_none() && live.folder == self.folder);
        if has_root {
            return;
        }
        // An open failed or was cancelled after deferring scope release; finish the release
        // off the drop path so we never block on `mutation` here.
        if let (Some(runtime), Some(engine), Some(service)) = (
            self.service.runtime(),
            self.service.built.get().cloned(),
            self.service.this.upgrade(),
        ) {
            let folder = self.folder.clone();
            runtime.spawn(async move {
                service.release_deferred_scope(&engine, &folder).await;
            });
        }
    }
}

type RetiringSlot = Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>;

struct ReadonlySubscriber {
    attach_id: String,
    sink: EventSink<ChatEvent>,
    root_id: Option<String>,
}

enum Registration {
    Root,
    ResumingRoot,
    Child(String),
}

fn writable(sessions: &HashMap<String, Arc<LiveSession>>, id: &str) -> bool {
    let Some(live) = sessions.get(id) else {
        return false;
    };
    let root = live
        .root_id
        .as_ref()
        .map_or(Some(live), |root| sessions.get(root));
    root.is_some_and(|root| !root.pending_resume.load(Ordering::Acquire))
}

enum Loaded<'a> {
    Live(Held<'a>),
    /// A Done root or a child whose root is not loaded.
    RootClosed {
        engine: Arc<Engine>,
        infos: Vec<axo::SessionInfo>,
    },
}

fn children_of<'a>(
    sessions: &'a HashMap<String, Arc<LiveSession>>,
    id: &'a str,
) -> impl Iterator<Item = &'a String> + 'a {
    sessions
        .iter()
        .filter(move |(_, live)| live.root_id.as_deref() == Some(id))
        .map(|(id, _)| id)
}

#[derive(Default)]
struct EngineSlot {
    models_watch: Option<tokio::task::JoinHandle<()>>,
    browser_relay: Option<tokio::task::JoinHandle<()>>,
    /// The `models.jsonc` error from the last build or reload.
    models_error: Option<String>,
    /// The inputs of the last completed registry build or reload.
    reloaded: Option<ReloadStamp>,
}

/// The registry inputs a reload applies: `models.jsonc`'s modification time and length
/// (`None` when it is missing) and `extendedContext`.
#[derive(Clone, Copy, PartialEq)]
struct ReloadStamp {
    models: Option<(SystemTime, u64)>,
    extended_context: bool,
}

impl ReloadStamp {
    fn read(dirs: &HostDirs, extended_context: bool) -> Result<Self, ApiError> {
        let path = dirs.models_path();
        let models = match std::fs::metadata(&path) {
            Ok(meta) => Some((
                meta.modified().map_err(|e| ApiError::Io(e.to_string()))?,
                meta.len(),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(ApiError::Io(format!("{}: {error}", path.display()))),
        };
        Ok(Self {
            models,
            extended_context,
        })
    }
}

/// Whether a host pass reloads the registry even when its inputs look unchanged.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Reload {
    IfChanged,
    Force,
}

impl Drop for EngineSlot {
    fn drop(&mut self) {
        if let Some(task) = self.models_watch.take() {
            task.abort();
        }
    }
}

pub(crate) fn project_access(_folder: &Path) -> ProjectAccess {
    // Workspace Trust (roadmap Phase 4) replaces this body.
    ProjectAccess::Trust
}

/// The cause alone, without the category prefix `ApiError` displays, for a sentence
/// shown to the user.
fn cause(error: ApiError) -> String {
    match error {
        ApiError::InvalidArgument(message)
        | ApiError::Internal(message)
        | ApiError::Io(message)
        | ApiError::Database(message)
        | ApiError::Service(message) => message,
        other => other.to_string(),
    }
}

pub(crate) fn axo_error(error: axo::Error) -> ApiError {
    match &error {
        axo::Error::Busy => {
            ApiError::InvalidArgument("axo is busy: a run or maintenance is active".into())
        }
        axo::Error::SessionBusy { .. }
        | axo::Error::NoModel
        | axo::Error::ModelNotFound(_)
        | axo::Error::ModelBlocked { .. }
        | axo::Error::InvalidCommand { .. }
        | axo::Error::AgentNotRoot(_)
        | axo::Error::AgentNotSubagent(_)
        | axo::Error::SpawnBlocked(_)
        | axo::Error::ChildSession { .. }
        | axo::Error::UnknownModelRole(_)
        | axo::Error::InvalidModelSelector { .. }
        | axo::Error::InvalidArchive { .. }
        | axo::Error::UnsupportedByBackend { .. }
        | axo::Error::DriverNotFound(_)
        | axo::Error::SessionClosed
        | axo::Error::InvalidInput(_) => ApiError::InvalidArgument(error.to_string()),
        axo::Error::EntryNotFound(_)
        | axo::Error::NoPendingQuestion(_)
        | axo::Error::ModeNotFound(_)
        | axo::Error::AgentNotFound(_)
        | axo::Error::SessionNotFound(_)
        | axo::Error::NoPendingResult(_)
        | axo::Error::NotQueued(_) => ApiError::NotFound(error.to_string()),
        axo::Error::Ai(_)
        | axo::Error::Completion { .. }
        | axo::Error::SkillNotFound(_)
        | axo::Error::Agent(_)
        | axo::Error::Io { .. }
        | axo::Error::Config { .. }
        | axo::Error::Scheme(_)
        | axo::Error::Host(_)
        | axo::Error::InvalidSessionHeader { .. }
        | axo::Error::Compaction(_)
        | axo::Error::MaintenanceAborted
        | axo::Error::Side(_)
        | axo::Error::SideAborted
        | axo::Error::ContextChanged
        | axo::Error::InvalidHistory(_) => ApiError::Internal(format!("axo: {error}")),
    }
}

/// Resolves when `rx` changes; never once it is absent or its sender is gone.
async fn changed_while_open(rx: &mut Option<watch::Receiver<u64>>) {
    if let Some(changes) = rx.as_mut() {
        if changes.changed().await.is_ok() {
            return;
        }
    }
    *rx = None;
    std::future::pending().await
}

/// Converts axo's byte ranges into the UTF-16 offsets the composer indexes by.
fn utf16_matches(text: &str, matches: Vec<axo::KeywordMatch>) -> Vec<ChatKeywordMatch> {
    // axo returns matches in text order and never overlapping, so one forward walk
    // converts every boundary.
    let (mut byte, mut units) = (0usize, 0u32);
    let mut utf16 = |to: usize| {
        units += text[byte..to].encode_utf16().count() as u32;
        byte = to;
        units
    };
    matches
        .into_iter()
        .map(|found| {
            let start = utf16(found.range.start);
            let end = utf16(found.range.end);
            ChatKeywordMatch {
                start,
                end,
                name: found.name,
            }
        })
        .collect()
}

/// How long a session with no file yet stays loaded while unattached: long enough for a
/// reconnect or a window move to reattach, since a retired unwritten session cannot be reopened.
const UNWRITTEN_GRACE: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(60)
};

impl AxoService {
    pub(crate) fn new(
        db: Arc<DatabaseService>,
        dirs: HostDirs,
        supervision: Supervision,
        bun: Option<PathBuf>,
        events: EventSink<HostEvent>,
        notes: Arc<NotesService>,
        browser: Arc<axome_browser::BrowserService>,
        share: Arc<crate::services::share::ShareService>,
    ) -> Arc<Self> {
        let service = Arc::new_cyclic(|this: &Weak<Self>| {
            let credentials = Arc::new(FileCredentialStore::new(
                dirs.data.join("axo").join("auth.json"),
            ));
            let web = web::WebTools::new(dirs.clone(), Arc::clone(&credentials), this.clone());
            let memory = crate::services::memory::MemoryService::new(
                dirs.clone(),
                web.http.clone(),
                Arc::clone(&events),
            );
            Self {
                this: this.clone(),
                db,
                runtime: OnceLock::new(),
                store: Arc::new(JsonlStore::new(engine::sessions_root(&dirs))),
                credentials,
                web,
                browser,
                memory,
                notes,
                share: Arc::clone(&share),
                dirs,
                supervision,
                bun,
                events,
                built: OnceLock::new(),
                slot: Mutex::new(EngineSlot::default()),
                gate: tokio::sync::Mutex::new(()),
                login: tokio::sync::Mutex::new(None),
                sessions: Mutex::new(HashMap::new()),
                scope_release_deferred: Mutex::default(),
                readonly_subscribers: Mutex::new(HashMap::new()),
                board_rooms: Mutex::new(HashMap::new()),
                retiring: Mutex::new(HashMap::new()),
                opening: Mutex::new(HashMap::new()),
                opening_folders: Mutex::new(HashMap::new()),
                index: OnceLock::new(),
                closed: AtomicBool::new(false),
            }
        });
        let weak = Arc::downgrade(&service);
        share.bind_session_notifier(Arc::new(move |session_id| {
            if let Some(service) = weak.upgrade() {
                service.refresh_artifact_approvals(session_id);
            }
        }));
        service
    }

    pub(crate) fn refresh_share_registrations(self: &Arc<Self>) {
        let service = Arc::clone(self);
        self.spawn_background(async move {
            let roots: Vec<_> = service
                .sessions
                .lock()
                .values()
                .filter(|live| live.root_id.is_none())
                .cloned()
                .collect();
            for live in roots {
                let browser_scope = extensions::canonical_folder(&live.folder)
                    .unwrap_or_else(|_| live.folder.clone())
                    .to_string_lossy()
                    .into_owned();
                let schemes = service.host_schemes(&live.folder);
                let tools = service.host_tools(&live.folder, browser_scope);
                if let Err(error) = live.session.set_schemes(schemes).await {
                    tracing::warn!(%error, session_id = %live.id, "could not refresh session schemes");
                }
                if let Err(error) = live.session.set_tools(tools).await {
                    tracing::warn!(%error, session_id = %live.id, "could not refresh session tools");
                }
            }
        });
    }

    fn refresh_artifact_approvals(&self, session_id: &str) {
        let live = self.sessions.lock().get(session_id).cloned();
        if let Some(live) = live {
            let approvals = self.share.pending_for_session(session_id);
            if live.set_artifact_approvals(approvals) {
                self.emit_active_work();
            }
        }
    }

    /// Installs `engine`, built by a test over `self.store`, as `build_engine` would.
    #[cfg(test)]
    pub(crate) async fn install_engine(&self, engine: Engine) {
        self.bind_runtime();
        let engine = Arc::new(engine);
        let settings = HostSettings::load(&self.dirs).unwrap();
        engine
            .extensions
            .initialize(self, Arc::downgrade(&engine), &settings.layer)
            .await
            .unwrap();
        {
            let mut slot = self.slot.lock();
            slot.models_watch = Some(self.watch_host_models(&engine));
            slot.reloaded = Some(ReloadStamp::read(&self.dirs, settings.extended_context).unwrap());
        }
        let _ = self.built.set(engine);
    }

    fn runtime(&self) -> Option<&Handle> {
        if let Some(handle) = self.runtime.get() {
            return Some(handle);
        }
        let handle = Handle::try_current().ok()?;
        let bound = self.runtime.get_or_init(|| {
            let mut rx = self.browser.subscribe_events();
            let events = Arc::clone(&self.events);
            let weak = self.this.clone();
            let relay = handle.spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(axome_browser::BrowserEvent::TabPresented { tab, session_id }) => {
                            deliver(
                                &events,
                                HostEvent::BrowserPresented(
                                    crate::operations::browser::to_presented_event(tab, session_id),
                                ),
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                    if weak
                        .upgrade()
                        .is_none_or(|service| service.closed.load(Ordering::Acquire))
                    {
                        break;
                    }
                }
            });
            self.slot.lock().browser_relay = Some(relay);
            handle
        });
        Some(bound)
    }

    pub(crate) fn spawn_background(
        &self,
        fut: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        if let Some(runtime) = self.runtime() {
            runtime.spawn(fut);
        }
    }

    #[cfg(test)]
    pub(crate) fn bind_runtime(&self) {
        let _ = self.runtime();
    }
    pub(crate) fn bind_index(&self, index: &Arc<SessionIndexService>) {
        let _ = self.index.set(Arc::downgrade(index));
    }
    pub(crate) fn block_on<F: Future>(&self, f: F) -> Result<F::Output, ApiError> {
        Ok(self
            .runtime()
            .ok_or_else(|| ApiError::Internal("axo has no runtime".into()))?
            .block_on(f))
    }

    /// The engine, built on first use and reconciled with the current settings and
    /// `models.jsonc`. An unchanged engine is returned without waiting for the gate.
    pub(crate) async fn engine(&self) -> Result<Arc<Engine>, ApiError> {
        let _ = self.runtime();
        self.ensure_open()?;
        let Some(engine) = self.built.get().cloned() else {
            return self.build_engine().await;
        };
        if !self.reconciled(&engine)? {
            self.reconcile(engine.clone(), Reload::IfChanged).await?;
        }
        Ok(engine)
    }

    /// Whether `engine` already reflects the settings and `models.jsonc` on disk. A policy that
    /// cannot be read or was already refused does not count as a difference.
    fn reconciled(&self, engine: &Engine) -> Result<bool, ApiError> {
        let settings = HostSettings::load(&self.dirs)?;
        if let Ok(policy) = &settings.policy {
            if !engine.policy.settled(policy) {
                return Ok(false);
            }
        }
        let stamp = ReloadStamp::read(&self.dirs, settings.extended_context)?;
        Ok(self.slot.lock().reloaded == Some(stamp))
    }

    async fn build_engine(&self) -> Result<Arc<Engine>, ApiError> {
        let _gate = self.gate.lock().await;
        self.ensure_open()?;
        // Built by the pass this one queued behind, from settings at least as new as ours.
        if let Some(engine) = self.built.get() {
            return Ok(engine.clone());
        }
        let settings = HostSettings::load(&self.dirs)?;
        let stamp = ReloadStamp::read(&self.dirs, settings.extended_context)?;
        let supervision = match self.supervision {
            Supervision::ProcessGroup => axo::Supervision::ProcessGroup,
            Supervision::Cgroup => axo::Supervision::Cgroup {
                program: std::env::current_exe()
                    .map_err(|error| ApiError::Internal(error.to_string()))?,
                args: vec![SUPERVISOR_ROUTE.into()],
                cgroup_root: None,
            },
        };
        let (engine, models_error) = Engine::build(
            &self.dirs,
            self.store.clone(),
            &self.db,
            self.credentials.clone(),
            supervision,
            &settings,
            self.bun.as_deref(),
        )
        .await?;
        let engine = Arc::new(engine);
        match &settings.agy {
            Ok(agy) => {
                engine.agy.apply(&engine.axo, &self.dirs, *agy).await;
            }
            Err(error) => tracing::warn!(%error, "agy configuration failed"),
        }
        engine
            .extensions
            .initialize(self, Arc::downgrade(&engine), &settings.layer)
            .await?;
        {
            let mut slot = self.slot.lock();
            slot.models_watch = Some(self.watch_host_models(&engine));
            slot.models_error = models_error;
            slot.reloaded = Some(stamp);
        }
        let _ = self.built.set(engine.clone());
        Ok(engine)
    }

    /// Runs one host pass on its own task: a caller that stops waiting never cancels it.
    pub(super) async fn reconcile(
        &self,
        engine: Arc<Engine>,
        reload: Reload,
    ) -> Result<(), ApiError> {
        let service = self
            .this
            .upgrade()
            .ok_or_else(|| ApiError::Internal("Axome is shutting down".into()))?;
        tokio::spawn(async move { service.pass(&engine, reload).await })
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?
    }

    /// Applies one global settings snapshot to `engine`: policy and extension enablement under
    /// the gate and the extension guard, then pi, then the registry reload. A policy or
    /// extension list that cannot be applied keeps its last working state and is logged; only
    /// settings I/O and the registry reload fail the pass.
    async fn pass(&self, engine: &Engine, reload: Reload) -> Result<(), ApiError> {
        let _gate = self.gate.lock().await;
        self.ensure_open()?;
        let settings = HostSettings::load(&self.dirs)?;
        {
            let mut state = engine.extensions.mutation.lock().await;
            if let Err(error) = self
                .publish_host_settings(engine, &mut state, &settings)
                .await
            {
                tracing::warn!(%error, "applying the global settings failed");
            }
        }
        // Outside the extension guard: stopping pi's helper must never hold up extensions.
        match settings.pi {
            Ok(pi) => {
                let supervisor = engine.axo.supervisor();
                let bun = self.bun.as_deref();
                // Even between two empty provider sets: the pi status changed.
                if engine
                    .pi
                    .apply(&engine.models, supervisor, &self.dirs, pi, bun)
                    .await
                {
                    self.emit_models_changed();
                }
            }
            Err(error) => tracing::warn!(%error, "pi configuration failed"),
        }
        match settings.agy {
            Ok(agy) => {
                engine.agy.apply(&engine.axo, &self.dirs, agy).await;
            }
            Err(error) => tracing::warn!(%error, "agy configuration failed"),
        }
        let stamp = ReloadStamp::read(&self.dirs, settings.extended_context)?;
        if reload == Reload::IfChanged && self.slot.lock().reloaded == Some(stamp) {
            return Ok(());
        }
        let models_error =
            engine::reload(&engine.models, &self.dirs, settings.extended_context).await?;
        let mut slot = self.slot.lock();
        slot.models_error = models_error;
        slot.reloaded = Some(stamp);
        Ok(())
    }

    /// Applies a `models.jsonc` edit reported by the settings watcher (called off the runtime).
    pub(crate) fn models_file_changed(&self) {
        let (Some(service), Some(runtime)) = (self.this.upgrade(), self.runtime()) else {
            return;
        };
        runtime.spawn(async move {
            // Nothing to reload yet: the first `engine()` reads the file.
            if service.built.get().is_none() {
                return;
            }
            // Passes queue on the gate and skip a stamp already reloaded, so a burst of
            // watcher events reloads at most once per file change.
            if let Err(error) = service.engine().await {
                tracing::warn!(%error, "models.jsonc reload failed");
            }
        });
    }

    /// Re-runs model discovery after a credential or config change.
    pub(crate) async fn reload_models(&self) -> Result<(), ApiError> {
        if let Some(engine) = self.built.get().cloned() {
            self.reconcile(engine, Reload::Force).await?;
        }
        Ok(())
    }

    /// Fetches the model catalog and re-runs discovery; the registry keeps its previous catalog
    /// when the fetch fails.
    pub(crate) async fn refresh_models(&self) -> Result<(), ApiError> {
        // One host reload: a fresh build already read everything.
        let engine = match self.built.get().cloned() {
            Some(engine) => {
                self.reconcile(engine.clone(), Reload::Force).await?;
                engine
            }
            None => self.engine().await?,
        };
        let drivers = engine.axo.drivers();
        let driver_ids: Vec<String> = drivers.drivers().into_iter().map(|d| d.id).collect();
        let (catalog, pi, driver_results) = tokio::join!(
            engine.models.refresh(),
            engine.pi.refresh(),
            futures_util::future::join_all(driver_ids.into_iter().map(|id| async move {
                let outcome = drivers.refresh_models(&id).await;
                (id, outcome.err())
            })),
        );
        let failures: Vec<_> = [
            catalog
                .err()
                .map(|error| format!("Model catalog refresh failed: {error}")),
            pi.err().map(|error| format!("pi refresh failed: {error}")),
        ]
        .into_iter()
        .flatten()
        .chain(
            driver_results
                .into_iter()
                .filter_map(|(id, err)| err.map(|error| format!("{id} refresh failed: {error}"))),
        )
        .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Internal(failures.join("; ")))
        }
    }

    pub(crate) async fn agy_update(&self) -> Result<axome_protocol::axo::AxoAgyStatus, ApiError> {
        self.engine().await?.agy.update().await
    }

    /// The `models.jsonc` error from the last build or reload, if any.
    pub(crate) async fn models_error(&self) -> Option<String> {
        self.slot.lock().models_error.clone()
    }

    /// Forwards the registry's change channels as host events until the registry is dropped.
    pub(super) fn watch_models(&self, models: &axo_ai::Models) -> tokio::task::JoinHandle<()> {
        self.watch_changes(models, [None, None, None])
    }

    /// `watch_models` for the host engine, also following its drivers and the agy bridge.
    fn watch_host_models(&self, engine: &Engine) -> tokio::task::JoinHandle<()> {
        let drivers = engine.axo.drivers();
        self.watch_changes(
            &engine.models,
            [
                Some(drivers.subscribe()),
                Some(drivers.subscribe_usage()),
                Some(engine.agy.subscribe()),
            ],
        )
    }

    /// `[drivers, driver_usage, agy]`: the host-only channels, absent for an extension scope.
    fn watch_changes(
        &self,
        models: &axo_ai::Models,
        [mut drivers, mut driver_usage, mut agy]: [Option<watch::Receiver<u64>>; 3],
    ) -> tokio::task::JoinHandle<()> {
        let mut models_changed = models.subscribe();
        let mut usage_changed = models.subscribe_usage();
        let events = self.events.clone();
        tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    changed = models_changed.changed() => changed.map(|()| HostEvent::ModelsChanged),
                    changed = usage_changed.changed() => changed.map(|()| HostEvent::UsageChanged),
                    () = changed_while_open(&mut drivers) => Ok(HostEvent::ModelsChanged),
                    () = changed_while_open(&mut driver_usage) => Ok(HostEvent::UsageChanged),
                    () = changed_while_open(&mut agy) => Ok(HostEvent::ModelsChanged),
                };
                let Ok(event) = event else { break };
                deliver(&events, event);
            }
        })
    }

    /// The regex rules of the policy the engine last applied; none before the first engine.
    pub(crate) async fn policy_rules(&self) -> axome_protocol::axo_settings::AxoModelPolicyRules {
        self.built
            .get()
            .map(|engine| engine.policy.with_applied(|policy| policy.rules.clone()))
            .unwrap_or_default()
    }

    /// One registry publication and the policy the engine had applied to it, read together under
    /// the policy lock so a row's lock reason never comes from a different policy than its state.
    pub(crate) async fn published_models(
        &self,
    ) -> Result<(axo_ai::ModelsSnapshot, AxoModelPolicy), ApiError> {
        let engine = self.engine().await?;
        Ok(engine
            .policy
            .with_applied(|policy| (engine.models.snapshot(), policy.clone())))
    }

    pub(super) fn emit_models_changed(&self) {
        deliver(&self.events, HostEvent::ModelsChanged);
    }

    pub(super) async fn sync_models_after_credential_change(&self) {
        if let Err(error) = self.reload_models().await {
            tracing::warn!(%error, "Reloading models after credential change failed");
        }
        self.emit_models_changed();
    }

    async fn axo(&self) -> Result<Arc<Axo>, ApiError> {
        Ok(self.engine().await?.axo.clone())
    }

    async fn options<'a>(
        &self,
        engine: &'a Engine,
        state: &mut ExtensionState,
        folder: &Path,
        model: Option<String>,
        thinking: Option<ThinkingLevel>,
    ) -> Result<(SessionOptions, SessionExtensions, ExtensionOwner<'a>), ApiError> {
        let canonical = extensions::canonical_folder(folder)?;
        let browser_scope = canonical.to_string_lossy().into_owned();
        let scope = engine.extensions.scope(state, self, &canonical).await?;
        let (recorded, owner) = match scope {
            Some(scope) => (
                SessionExtensions::Project(canonical),
                ExtensionOwner::Project(scope),
            ),
            None => (
                SessionExtensions::Host,
                ExtensionOwner::Host(&engine.extensions.manager),
            ),
        };
        let plans_dir = config::plans_dir(&self.dirs, folder).unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read plansDir; using the default");
            axome_protocol::axo_settings::DEFAULT_PLANS_DIR.to_owned()
        });
        let tools = self.host_tools(folder, browser_scope);
        let options = owner.compose(SessionOptions {
            cwd: folder.to_owned(),
            model,
            thinking,
            ask_enabled: true,
            project_access: Some(project_access(folder)),
            exec_env: Some(Arc::new(env::FolderExecEnv::new(
                self.db.clone(),
                folder.to_owned(),
            ))),
            host: axo::Registrations {
                definitions: bundled::definitions(
                    bundled::session_modes(
                        &plans_dir,
                        &self.dirs.backgrounds_dir(),
                        &self.dirs.settings_path(),
                    ),
                    engine.bundled_skills.clone(),
                ),
                sections: bundled::sections(),
                tools,
                schemes: self.host_schemes(folder),
                commands: commands::host_commands(),
                tool_policies: vec![
                    Arc::new(plan::PlanNames {
                        dirs: self.dirs.clone(),
                        folder: folder.to_owned(),
                    }),
                    Arc::new(crate::services::share::tool::ArtifactPolicy),
                ],
                ..Default::default()
            },
            recovery: RecoveryPolicy::Resume,
            ..Default::default()
        });
        Ok((options, recorded, owner))
    }

    fn host_tools(&self, folder: &Path, browser_scope: String) -> Vec<axo::HostTool> {
        let mut tools = self.web.host_tools(folder);
        tools.extend(
            self.browser
                .host_tools(browser_scope, config::browser_config(&self.dirs, folder)),
        );
        tools.extend(self.memory.host_tools(folder));
        tools.extend(self.notes.host_tools(folder));
        if self.share.has_hosts() {
            tools.extend(self.share.host_tools());
        }
        tools.push(axo_steps::host_tool());
        tools
    }

    fn host_schemes(&self, folder: &Path) -> Vec<Arc<dyn axo::Scheme>> {
        let mut schemes = self.web.host_schemes();
        schemes.extend(self.memory.scheme(folder));
        schemes.push(self.notes.scheme(folder));
        if self.share.has_hosts() {
            schemes.push(self.share.scheme());
        }
        schemes
    }

    fn ensure_open(&self) -> Result<(), ApiError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ApiError::Internal("Axome is shutting down".into()));
        }
        Ok(())
    }

    fn held(&self, folder: &Path, id: &str, resuming: bool) -> Result<Option<Held<'_>>, ApiError> {
        let live = {
            let sessions = self.sessions.lock();
            if !resuming && !writable(&sessions, id) {
                return Ok(None);
            }
            let Some(live) = sessions.get(id) else {
                return Ok(None);
            };
            if live.folder != folder {
                return Err(ApiError::NotFound(format!("axo session {id}")));
            }
            live.pin();
            live.clone()
        };
        Ok(Some(Held {
            service: self,
            live,
            admitted: false,
        }))
    }

    async fn live(&self, folder: &Path, id: &str) -> Result<Held<'_>, ApiError> {
        match self.load(folder, id, false).await? {
            Loaded::Live(held) => Ok(held),
            Loaded::RootClosed { .. } => Err(ApiError::InvalidArgument(
                "Session is read-only until resumed".into(),
            )),
        }
    }

    pub(crate) async fn artifact_approve(
        &self,
        folder: &Path,
        id: &str,
        call_id: &str,
        input: axome_protocol::share::ArtifactApproveInput,
    ) -> Result<(), ApiError> {
        let _held = self
            .held(folder, id, false)?
            .ok_or_else(|| ApiError::NotFound(format!("axo session {id}")))?;
        self.share.approve(id, call_id, input).await
    }

    pub(crate) fn artifact_decline(
        &self,
        folder: &Path,
        id: &str,
        call_id: &str,
        reason: Option<String>,
    ) -> Result<(), ApiError> {
        let _held = self
            .held(folder, id, false)?
            .ok_or_else(|| ApiError::NotFound(format!("axo session {id}")))?;
        self.share.decline(id, call_id, reason)
    }

    pub(crate) fn artifact_set_auto_approve(
        &self,
        folder: &Path,
        id: &str,
        artifact_id: &str,
        enabled: bool,
    ) -> Result<(), ApiError> {
        let _held = self
            .held(folder, id, false)?
            .ok_or_else(|| ApiError::NotFound(format!("axo session {id}")))?;
        self.share.set_auto_approve(id, artifact_id, enabled);
        Ok(())
    }

    /// `live` for input that starts or joins a run, admitted so `finish` refuses until it lands.
    async fn admitted(&self, folder: &Path, id: &str) -> Result<Held<'_>, ApiError> {
        // Evicted between load and admission: load again, which refuses a chat now Done.
        loop {
            if let Some(held) = self.live(folder, id).await?.admit() {
                return Ok(held);
            }
        }
    }

    async fn lock_opening(&self, id: &str) -> OpeningGuard<'_> {
        let gate = {
            let mut opening = self.opening.lock();
            let entry = opening
                .entry(id.to_owned())
                .or_insert_with(|| OpeningEntry {
                    gate: Arc::new(tokio::sync::Mutex::new(())),
                    waiters: 0,
                });
            entry.waiters += 1;
            Arc::clone(&entry.gate)
        };
        let mut guard = OpeningGuard {
            service: self,
            id: id.to_owned(),
            _guard: None,
        };
        guard._guard = Some(gate.lock_owned().await);
        guard
    }

    /// Marks a trusted project folder as having an in-flight open/create/fork so
    /// `release_deferred_scope` defers teardown while `mutation` is dropped across awaits.
    fn track_opening_folder(&self, recorded: &SessionExtensions) -> Option<OpeningFolderGuard<'_>> {
        let SessionExtensions::Project(folder) = recorded else {
            return None;
        };
        let mut opening = self.opening_folders.lock();
        *opening.entry(folder.clone()).or_insert(0) += 1;
        Some(OpeningFolderGuard {
            service: self,
            folder: folder.clone(),
        })
    }

    async fn load(&self, folder: &Path, id: &str, open_root: bool) -> Result<Loaded<'_>, ApiError> {
        self.ensure_open()?;
        if let Some(held) = self.held(folder, id, open_root)? {
            return Ok(Loaded::Live(held));
        }
        let _opening = self.lock_opening(id).await;
        self.ensure_open()?;
        if let Some(held) = self.held(folder, id, open_root)? {
            return Ok(Loaded::Live(held));
        }
        // A pending resume may clear Done while we read metadata. Never reopen a
        // registered session's locked journal, even if that resume has since retired it.
        let provisional = self.sessions.lock().contains_key(id);
        self.wait_retiring(id).await;
        let engine = self.engine().await?;
        let infos = engine.axo.list_sessions(folder).await.map_err(axo_error)?;
        if provisional {
            return Ok(match self.held(folder, id, open_root)? {
                Some(held) => Loaded::Live(held),
                None => Loaded::RootClosed { engine, infos },
            });
        }
        let (info, root_info) = find_session_and_root(&infos, id)?;
        if info.spawn.is_none() {
            let done = self.is_done(&info.id);
            if !open_root && done {
                return Ok(Loaded::RootClosed { engine, infos });
            }
            return self
                .reopen(folder, &info.path, &engine, done)
                .await
                .map(Loaded::Live);
        }
        let root_held = match root_info {
            Some(root) => self.held(folder, &root.id, open_root)?,
            None => None,
        };
        let root_held = if let Some(held) = root_held {
            held
        } else {
            if !open_root {
                return Ok(Loaded::RootClosed { engine, infos });
            }
            let root = root_info
                .ok_or_else(|| ApiError::NotFound("Parent root session no longer exists".into()))?;
            let _root_opening = self.lock_opening(&root.id).await;
            self.ensure_open()?;
            if let Some(held) = self.held(folder, &root.id, open_root)? {
                held
            } else {
                self.wait_retiring(&root.id).await;
                self.reopen(folder, &root.path, &engine, self.is_done(&root.id))
                    .await?
            }
        };
        let child = engine.axo.session(id).await.map_err(axo_error)?;
        self.register(
            folder.to_owned(),
            child,
            Registration::Child(root_held.id.clone()),
            engine,
            (root_held.extension_owner.clone(), root_held.models.clone()),
            None,
        )
        .await
        .map(Loaded::Live)
    }

    async fn reopen(
        &self,
        folder: &Path,
        path: &Path,
        engine: &Arc<Engine>,
        done: bool,
    ) -> Result<Held<'_>, ApiError> {
        let (options, recorded, owner, models, folder_guard) = {
            let mut state = engine.extensions.mutation.lock().await;
            self.ensure_open()?;
            let (options, recorded, owner) =
                self.options(engine, &mut state, folder, None, None).await?;
            let models = options
                .models
                .clone()
                .unwrap_or_else(|| engine.models.clone());
            let folder_guard = self.track_opening_folder(&recorded);
            (options, recorded, owner, models, folder_guard)
        };
        let session = engine
            .axo
            .open_session(path, options)
            .await
            .map_err(axo_error)?;
        let held = {
            let _state = engine.extensions.mutation.lock().await;
            self.register(
                folder.to_owned(),
                Arc::new(session),
                if done {
                    Registration::ResumingRoot
                } else {
                    Registration::Root
                },
                engine.clone(),
                (recorded, models),
                Some(owner),
            )
            .await?
        };
        drop(folder_guard);
        // Recovery can journal an interruption inside open_session, before relay attachment.
        self.schedule_refresh(folder);
        Ok(held)
    }

    async fn register(
        &self,
        folder: PathBuf,
        session: Arc<axo::Session>,
        registration: Registration,
        engine: Arc<Engine>,
        selection: (SessionExtensions, Arc<axo_ai::Models>),
        owner: Option<ExtensionOwner<'_>>,
    ) -> Result<Held<'_>, ApiError> {
        if let Some(owner) = &owner {
            owner.attach(&session).await;
        }
        let diagnostics = owner
            .as_ref()
            .map_or_else(Vec::new, |owner| owner.session_diagnostics(session.id()));
        let root_id = match &registration {
            Registration::Child(root) => Some(root.clone()),
            _ => None,
        };
        let child_meta = match (&root_id, session.spawn_link()) {
            (Some(root_id), Some(spawn)) => {
                let job_id = (spawn.team.is_none() && spawn.name.is_none())
                    .then(|| {
                        self.resolve_child_job_id(root_id, &spawn.parent_session_id, session.id())
                    })
                    .flatten();
                Some(convert::child_meta(spawn, job_id))
            }
            _ => None,
        };
        let live = LiveSession::start(
            self.this.clone(),
            folder.clone(),
            session,
            root_id.clone(),
            child_meta,
            engine,
            selection,
            diagnostics,
        )
        .await;
        live.pin();
        if matches!(registration, Registration::ResumingRoot) {
            live.pending_resume.store(true, Ordering::Release);
        }
        let mut upgrade_children = Vec::new();
        let failure = {
            let mut sessions = self.sessions.lock();
            if let Err(error) = self.ensure_open() {
                Some(error)
            } else if root_id
                .as_deref()
                .is_some_and(|rid| !sessions.contains_key(rid))
            {
                Some(ApiError::NotFound(
                    "Parent root session no longer exists".into(),
                ))
            } else {
                sessions.insert(live.id.clone(), live.clone());
                if root_id.is_none() && !matches!(registration, Registration::ResumingRoot) {
                    self.upgrade_board_locked(&live);
                    upgrade_children =
                        readonly_children_of(&self.readonly_subscribers.lock(), &live.id);
                }
                None
            }
        };
        if let Some(error) = failure {
            live.unpin();
            if let Some(owner) = &owner {
                owner.detach(&live.id);
            }
            live.release_detached().await;
            return Err(error);
        }
        self.spawn_child_readonly_upgrades(&live, upgrade_children);
        self.emit_session_membership_change(&live);
        Ok(Held {
            service: self,
            live,
            admitted: false,
        })
    }

    fn emit_active_work(&self) {
        deliver(&self.events, HostEvent::ActiveWorkChanged);
    }

    fn emit_session_membership_change(&self, live: &LiveSession) {
        if live.is_listed() {
            self.emit_active_work();
        }
    }

    pub fn active_chats(&self) -> Vec<axome_protocol::active_work::ActiveChatItem> {
        let lives: Vec<_> = self.sessions.lock().values().cloned().collect();
        let mut items: Vec<_> = lives
            .into_iter()
            .filter_map(|live| live.active_chat_item())
            .collect();
        items.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        items
    }

    fn index(&self) -> Option<Arc<SessionIndexService>> {
        self.index.get().and_then(Weak::upgrade)
    }

    fn is_done(&self, id: &str) -> bool {
        self.index().is_some_and(|index| index.is_done(id))
    }

    fn run_ended(&self, id: &str, run_id: &str) {
        if let Some(index) = self.index() {
            if let Err(error) = index.mark_unseen(id, run_id) {
                tracing::warn!(%error, id, "could not mark chat unseen");
            }
        }
    }

    fn schedule_refresh(&self, folder: &Path) {
        if let Some(index) = self.index() {
            index.schedule(folder);
        }
    }

    fn maybe_unload(&self, id: &str) {
        let mut parent_to_check = None;
        let retired = {
            let mut sessions = self.sessions.lock();
            let Some(live) = sessions.get(id) else { return };
            if let Some(root_id) = live.root_id.clone() {
                if !live.idle_and_unattached() {
                    return;
                }
                let Some(live) = sessions.remove(id) else {
                    return;
                };
                self.retire(live, false);
                parent_to_check = Some(root_id);
                None
            } else {
                if !live.idle_and_unattached() || children_of(&sessions, id).next().is_some() {
                    return;
                }
                if live.session.path().exists() {
                    let Some(live) = sessions.remove(id) else {
                        return;
                    };
                    self.retire(live.clone(), false);
                    Some(live)
                } else {
                    drop(sessions);
                    // axo creates the session file on the first submission; a session without one cannot be reopened once retired, so its owner gets UNWRITTEN_GRACE to reattach.
                    self.retire_unwritten_later(id);
                    return;
                }
            }
        };
        if let Some(root_id) = parent_to_check {
            self.maybe_unload(&root_id);
        }
        if let Some(live) = retired {
            self.emit_session_membership_change(&live);
        }
    }

    fn retire_unwritten_later(&self, id: &str) {
        let Some(runtime) = self.runtime() else {
            return;
        };
        let this = self.this.clone();
        let id = id.to_owned();
        runtime.spawn(async move {
            tokio::time::sleep(UNWRITTEN_GRACE).await;
            let Some(service) = this.upgrade() else {
                return;
            };
            let retired = {
                let mut sessions = service.sessions.lock();
                if sessions
                    .get(&id)
                    .is_some_and(|live| live.idle_and_unattached())
                    && children_of(&sessions, &id).next().is_none()
                {
                    sessions
                        .remove(&id)
                        .inspect(|live| service.retire(live.clone(), false))
                } else {
                    None
                }
            };
            if let Some(live) = retired {
                service.emit_session_membership_change(&live);
            }
        });
    }
    // Called with the registry locked so reopen cannot miss the retirement barrier.
    fn retire(&self, live: Arc<LiveSession>, capture: bool) {
        self.share.clear_session(&live.id);
        live.abort_relay();
        if live.root_id.is_none() {
            self.abort_board_relay(&live.id);
        }
        if let Some(runtime) = self.runtime() {
            let id = live.id.clone();
            let service = self.this.clone();
            let task = runtime.spawn(async move {
                live.release().await;
                if let Some(service) = service.upgrade() {
                    if capture && live.conversed() {
                        service.memory_capture(&live, MemoryCaptureTrigger::Close, None);
                    }
                    if live.root_id.is_none() {
                        service
                            .release_deferred_scope(&live.engine, &live.folder)
                            .await;
                    }
                }
            });
            self.retiring
                .lock()
                .insert(id, Arc::new(tokio::sync::Mutex::new(Some(task))));
        }
    }

    fn memory_capture(
        &self,
        live: &LiveSession,
        trigger: MemoryCaptureTrigger,
        anchor_entry_id: Option<String>,
    ) {
        if self.closed.load(Ordering::Acquire) || live.root_id.is_some() {
            return;
        }
        self.memory.capture(
            crate::services::memory::capture::CaptureJob {
                folder: live.folder.clone(),
                session_path: live.session.path().to_owned(),
                session_id: live.id.clone(),
                host: crate::services::memory::capture::CaptureHost {
                    title: live.title(),
                    trigger,
                    anchor_entry_id,
                },
            },
            live.engine.axo.clone(),
        );
    }

    async fn wait_retiring(&self, id: &str) -> bool {
        let slot = self.retiring.lock().get(id).cloned();
        let Some(slot) = slot else {
            return false;
        };
        if let Some(task) = slot.lock().await.take() {
            if let Err(error) = task.await {
                tracing::warn!(%error, session_id = id, "axo retiring session task failed");
            }
        }
        let mut retiring = self.retiring.lock();
        if retiring
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, &slot))
        {
            retiring.remove(id);
        }
        true
    }

    /// Removes `id` (and, for a root, its children) from the registry, tells their
    /// subscribers, and retires them under the registry lock. Returns them, target last.
    fn evict(&self, id: &str, message: &str, capture: bool) -> Vec<Arc<LiveSession>> {
        self.evict_locked(&mut self.sessions.lock(), id, message, capture)
    }

    fn evict_locked(
        &self,
        sessions: &mut HashMap<String, Arc<LiveSession>>,
        id: &str,
        message: &str,
        capture: bool,
    ) -> Vec<Arc<LiveSession>> {
        let Some(target) = sessions.remove(id) else {
            return Vec::new();
        };
        let mut evicted = Vec::new();
        if target.root_id.is_none() {
            let children: Vec<_> = children_of(&sessions, id).cloned().collect();
            evicted.extend(children.into_iter().filter_map(|id| sessions.remove(&id)));
        }
        evicted.push(target);
        for live in &evicted {
            live.broadcast_closed(message.to_owned());
            self.retire(live.clone(), capture);
        }
        evicted
    }

    fn crashed(&self, id: &str, message: String) {
        let notice = format!("axo session stopped unexpectedly: {message}");
        let evicted = self.evict(id, &notice, false);
        if let Some(target) = evicted.last() {
            self.emit_session_membership_change(target);
        }
    }

    pub(crate) async fn models(&self) -> Result<Vec<ChatModel>, ApiError> {
        let engine = self.engine().await?;
        let (registry, origins, pi) = self.provider_origins_for_folder(None).await?;
        Ok(Self::available_models(&registry, engine.axo.drivers(), &origins, &pi.accounts).await)
    }

    /// Whether each provider in `all` can authenticate now, checked with its first model.
    /// Takes the caller's model list so the checks describe the rows it projects.
    async fn provider_auth<'a>(
        models: &axo_ai::Models,
        all: &'a [Arc<axo_ai::Model>],
    ) -> HashMap<&'a str, Result<(), axo_ai::Error>> {
        let mut auth = HashMap::new();
        for model in all {
            if !auth.contains_key(model.provider.as_str()) {
                auth.insert(model.provider.as_str(), models.auth(model).await.map(drop));
            }
        }
        auth
    }

    async fn available_models(
        registry: &axo_ai::Models,
        drivers: &axo::DriverRegistry,
        origins: &HashMap<String, ProviderExtensionOrigin>,
        pi_accounts: &HashSet<String>,
    ) -> Vec<ChatModel> {
        let all = registry.all();
        let auth = Self::provider_auth(registry, &all).await;
        let infos = registry.providers();
        let names: HashMap<&str, &str> = infos
            .iter()
            .map(|info| (info.id.as_str(), providers::provider_name(info)))
            .collect();
        let mut models: Vec<_> = all
            .iter()
            .filter(|m| auth.get(m.provider.as_str()).is_some_and(Result::is_ok))
            .map(|m| {
                convert::registry_model(
                    m,
                    names
                        .get(m.provider.as_str())
                        .copied()
                        .unwrap_or(&m.provider),
                    pi::via(&m.provider, pi_accounts, origins),
                    origins.get(&m.provider).map(|origin| origin.id.clone()),
                )
            })
            .collect();
        for account in providers::accounts(registry, drivers) {
            let providers::Account::Driver { info, factory } = account else {
                continue;
            };
            let signed_in = matches!(
                factory.auth_status().await,
                Ok(status)
                    if matches!(
                        status.state,
                        axo_ai::AuthState::SignedIn | axo_ai::AuthState::NotNeeded
                    )
            );
            if !signed_in {
                continue;
            }
            models.extend(
                info.models
                    .iter()
                    .filter(|dm| registry.policy_blockers(&dm.driver, &dm.id).is_empty())
                    .map(|dm| convert::driver_model(dm, &info.display_name)),
            );
        }
        models.sort_by(|a, b| {
            a.provider
                .cmp(&b.provider)
                .then_with(|| a.name.cmp(&b.name))
        });
        models
    }

    pub(crate) async fn keywords(&self) -> Result<Vec<AxoKeywordInfo>, ApiError> {
        let engine = self.engine().await?;
        Ok(
            bundled::catalog(&engine, &self.dirs.config, ProjectAccess::Ignore)?
                .keywords
                .iter()
                .map(|keyword| AxoKeywordInfo {
                    name: keyword.name.clone(),
                    description: keyword.description.clone(),
                })
                .collect(),
        )
    }

    /// Validates `settings`' model selectors: each one that is new, or names a role whose
    /// resolution changed since `previous`, must resolve in `models`.
    pub(crate) fn validate_model_selectors(
        &self,
        previous: &AxoSettings,
        settings: &AxoSettings,
        models: &axo_ai::Models,
        drivers: &axo::DriverRegistry,
    ) -> Result<(), ApiError> {
        for (name, selector) in &settings.model_roles {
            if !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                || selector.starts_with('@')
            {
                return Err(ApiError::InvalidArgument(format!("Invalid model role {name}: use a lowercase role name and a model selector, not another role")));
            }
            if name == "default" {
                return Err(ApiError::InvalidArgument(
                    "modelRoles.default was removed; set defaultModel".into(),
                ));
            }
        }
        if settings
            .default_model
            .as_deref()
            .is_some_and(|model| model.starts_with(['@', ':']))
        {
            return Err(ApiError::InvalidArgument(
                "defaultModel must be a model, not a role or a bare effort".into(),
            ));
        }

        let candidate = user_settings(settings)?;
        let before = user_settings(previous)?;
        let validate = |selector: &str, prior: Option<&str>| -> Result<(), ApiError> {
            let role_changed = || {
                let Some(role) = selector.strip_prefix('@') else {
                    return false;
                };
                let name = role.split(':').next().unwrap_or("");
                if before.model_roles.get(name) == candidate.model_roles.get(name) {
                    return false;
                }
                let bare = &selector[..name.len() + 1];
                let old = before.resolve_target(models, drivers, bare).ok();
                let new = candidate.resolve_target(models, drivers, bare).ok();
                old.as_ref().map(model_choice_key) != new.as_ref().map(model_choice_key)
            };
            if prior != Some(selector) || role_changed() {
                candidate
                    .resolve_target(models, drivers, selector)
                    .map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
            }
            Ok(())
        };

        for (name, selector) in &settings.model_roles {
            validate(selector, previous.model_roles.get(name).map(String::as_str))?;
        }
        if let Some(selector) = &settings.default_model {
            validate(selector, previous.default_model.as_deref())?;
        }
        if let Some(selector) = &settings.subagents.default_model {
            validate(selector, previous.subagents.default_model.as_deref())?;
        }
        for (name, selector) in &settings.subagents.models {
            validate(
                selector,
                previous.subagents.models.get(name).map(String::as_str),
            )?;
        }
        Ok(())
    }

    pub(crate) async fn catalog(&self, folder: &Path) -> Result<ChatModelCatalog, ApiError> {
        let engine = self.engine().await?;
        let (registry, origins, pi) = self.provider_origins_for_folder(Some(folder)).await?;
        let models =
            Self::available_models(&registry, engine.axo.drivers(), &origins, &pi.accounts).await;
        let catalog = bundled::catalog(&engine, folder, project_access(folder))?;
        let settings = &catalog.config.settings;
        let drivers = engine.axo.drivers();
        let choice = settings
            .default_model
            .as_deref()
            .and_then(|selector| settings.resolve_target(&registry, drivers, selector).ok());
        let user_settings = config::read_settings(
            &self.dirs.settings_path(),
            axome_protocol::settings::SettingsLayerKind::Global,
        )
        .map_err(axo_error)?;

        /// The role's resolved selector with suffixes in canonical order; `None` when the role is
        /// unset or its provider has no usable models.
        fn role_selector(
            settings: &axo::Settings,
            registry: &axo_ai::Models,
            drivers: &axo::DriverRegistry,
            models: &[ChatModel],
            name: &str,
        ) -> Option<String> {
            let original = settings.model_roles.get(name)?;
            let choice = settings
                .resolve_target(registry, drivers, &format!("@{name}"))
                .ok()?;
            let mut selector = if let Some(target) = &choice.target {
                if !models
                    .iter()
                    .any(|entry| entry.provider == target.provider())
                {
                    return None;
                }
                format!("{}/{}", target.provider(), target.id())
            } else {
                String::new()
            };
            for suffix in [
                choice.thinking.map(ThinkingLevel::as_str),
                choice.tier.map(ServiceTier::as_str),
            ]
            .into_iter()
            .flatten()
            {
                selector.push(':');
                selector.push_str(suffix);
            }
            // Reordering suffixes can accidentally name an actual model ID with colons.
            if settings
                .resolve_target(registry, drivers, &selector)
                .as_ref()
                .is_ok_and(|canonical| model_choice_key(canonical) == model_choice_key(&choice))
            {
                Some(selector)
            } else {
                Some(original.clone())
            }
        }

        // `modelRoles.default` is stripped on read, so `default` here is always `defaultModel`.
        let explicit = user_settings
            .as_ref()
            .and_then(|settings| settings.get("modelRoles"))
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flat_map(|roles| roles.keys())
            .filter(|name| *name != "default");
        let roles = settings
            .default_model
            .is_some()
            .then_some("default")
            .into_iter()
            .chain(explicit.map(String::as_str))
            .map(|name| ChatModelRole {
                name: name.to_owned(),
                model: role_selector(settings, &registry, drivers, &models, name),
            })
            .collect();
        let personas = convert::root_personas(&catalog.agents, folder);
        let default_agent = self
            .configured_default_agent(folder)?
            .and_then(|name| Self::resolve_default_persona(name, &catalog.agents));
        Ok(ChatModelCatalog {
            keeps_service_tier: settings.service_tier.on_model_change
                == axo::TierOnModelChange::Keep,
            default_model: choice
                .as_ref()
                .and_then(|choice| choice.target.as_ref())
                .map(axo::ActiveModel::selector)
                .filter(|selector| models.iter().any(|model| &model.selector == selector)),
            default_service_tier: convert::service_tier_to_wire(
                choice
                    .as_ref()
                    .and_then(|choice| choice.tier)
                    .unwrap_or_default(),
            ),
            default_thinking: convert::thinking_to_wire(
                choice
                    .and_then(|choice| choice.thinking)
                    .unwrap_or(ThinkingLevel::Medium),
            ),
            models,
            roles,
            personas,
            default_agent,
        })
    }

    pub(crate) async fn create(
        &self,
        folder: &Path,
        model: String,
        thinking: ChatThinking,
        service_tier: ChatServiceTier,
    ) -> Result<String, ApiError> {
        // Fresh UUID cannot race load/finish; track only trusted folder opens across the await.
        let engine = self.engine().await?;
        let (mut options, recorded, owner, models, folder_guard) = {
            let mut state = engine.extensions.mutation.lock().await;
            self.ensure_open()?;
            let (options, recorded, owner) = self
                .options(
                    &engine,
                    &mut state,
                    folder,
                    Some(model.clone()),
                    Some(convert::thinking_from_wire(thinking)),
                )
                .await?;
            let models = options
                .models
                .clone()
                .unwrap_or_else(|| engine.models.clone());
            let folder_guard = self.track_opening_folder(&recorded);
            (options, recorded, owner, models, folder_guard)
        };
        options.agent = self.default_persona(&engine, folder)?;
        let session = engine
            .axo
            .create_session(options)
            .await
            .map_err(axo_error)?;
        let tier = convert::service_tier_from_wire(service_tier);
        if session.capabilities().can_switch_tier {
            session
                .run_command(axo::Command::Tier { tier })
                .await
                .map_err(axo_error)?;
        }
        let id = {
            let _state = engine.extensions.mutation.lock().await;
            self.register(
                folder.to_owned(),
                Arc::new(session),
                Registration::Root,
                engine.clone(),
                (recorded, models),
                Some(owner),
            )
            .await?
            .id
            .clone()
        };
        drop(folder_guard);
        self.adopt_default_model(&model);
        Ok(id)
    }

    /// Saves `selector`, a pick a session just accepted, as `axo.defaultModel` when none is set,
    /// so the first pick becomes the base every unset role resolves to. Never fails the pick.
    fn adopt_default_model(&self, selector: &str) {
        // Roles and bare efforts are not models; `defaultModel` refuses them.
        if selector.starts_with(['@', ':']) {
            return;
        }
        let path = self.dirs.settings_path();
        let is_set = |axo: &serde_json::Value| {
            axo.get("defaultModel")
                .is_some_and(|model| !model.is_null())
        };
        // Read first so a pick with a default already set writes nothing and fires no event.
        let adopted =
            config::read_settings(&path, axome_protocol::settings::SettingsLayerKind::Global)
                .map_err(axo_error)
                .and_then(|current| {
                    if current.as_ref().is_some_and(is_set) {
                        return Ok(());
                    }
                    crate::services::settings::SettingsService::update_section(
                        &path,
                        "axo",
                        |mut axo| {
                            if !is_set(&axo) {
                                if axo.is_null() {
                                    axo = serde_json::json!({});
                                }
                                axo["defaultModel"] = selector.into();
                            }
                            Ok(axo)
                        },
                    )
                });
        if let Err(error) = adopted {
            tracing::warn!(%error, selector, "could not adopt the pick as defaultModel");
        }
    }

    /// `axo.defaultAgent` when it names a root persona in this folder's catalog.
    fn default_persona(&self, engine: &Engine, folder: &Path) -> Result<Option<String>, ApiError> {
        let Some(name) = self.configured_default_agent(folder)? else {
            return Ok(None);
        };
        let catalog = bundled::catalog(engine, folder, project_access(folder))?;
        Ok(Self::resolve_default_persona(name, &catalog.agents))
    }

    fn configured_default_agent(&self, folder: &Path) -> Result<Option<String>, ApiError> {
        Ok(config::host_setting(&self.dirs, folder, "defaultAgent")
            .map_err(axo_error)?
            .and_then(|value| value.as_str().map(str::to_owned)))
    }

    fn resolve_default_persona(
        name: String,
        agents: &[axo::context::agents::AgentDef],
    ) -> Option<String> {
        use axo::context::agents::AgentDef;

        let persona = agents.iter().any(|def| {
            matches!(def, AgentDef::Agent(spec)
                if spec.name == name && matches!(spec.run_as, axo::RunAs::Root | axo::RunAs::Any))
        });
        if persona {
            Some(name)
        } else {
            tracing::warn!("defaultAgent {name:?} is not a root persona; using Default");
            None
        }
    }

    /// Subscribes `sink` to the chat. Only a missing session or an unreadable journal
    /// fails: a chat whose folder is gone (`folder_missing`) or that cannot be opened for
    /// work is served read-only, with the reason in its state.
    pub(crate) async fn attach(
        &self,
        folder: &Path,
        id: &str,
        folder_missing: bool,
        attach_id: String,
        sink: EventSink<ChatEvent>,
    ) -> Result<(), ApiError> {
        loop {
            let loaded = if folder_missing {
                // A session still loaded from before its folder was deleted stays attachable.
                self.ensure_open()?;
                match self.held(folder, id, false)? {
                    Some(held) => Ok(Loaded::Live(held)),
                    None => Err(ChatBlocked::FolderMissing {
                        path: folder.to_string_lossy().into_owned(),
                    }),
                }
            } else {
                match self.load(folder, id, false).await {
                    Ok(loaded) => Ok(loaded),
                    Err(error @ ApiError::NotFound(_)) => return Err(error),
                    Err(error) => Err(ChatBlocked::OpenFailed {
                        message: cause(error),
                    }),
                }
            };
            let (engine, infos, blocked) = match loaded {
                Ok(Loaded::Live(held)) => {
                    let subscribed = {
                        let sessions = self.sessions.lock();
                        sessions
                            .get(id)
                            .filter(|current| Arc::ptr_eq(current, &held.live))
                            .map(|_| {
                                let mut readonly = self.readonly_subscribers.lock();
                                held.subscribe(attach_id.clone(), sink.clone())?;
                                if let Some(subs) = readonly.get_mut(id) {
                                    subs.retain(|existing| existing.attach_id != attach_id);
                                    if subs.is_empty() {
                                        readonly.remove(id);
                                    }
                                }
                                Ok(())
                            })
                    };
                    if let Some(result) = subscribed {
                        return result;
                    }
                    continue;
                }
                Ok(Loaded::RootClosed { engine, infos }) => (engine, infos, None),
                Err(blocked) => {
                    let engine = self.engine().await?;
                    let infos = engine.axo.list_sessions(folder).await.map_err(axo_error)?;
                    (engine, infos, Some(blocked))
                }
            };
            if self
                .attach_readonly(&engine, &infos, folder, id, &attach_id, &sink, blocked)
                .await?
            {
                return Ok(());
            }
        }
    }

    /// Serves the journal as a read-only snapshot and keeps `sink` for a later resume.
    /// Returns `false` when the session became writable meanwhile, so the caller attaches
    /// to it instead. `blocked` says why a chat that is not Done is served this way.
    #[allow(clippy::too_many_arguments)]
    async fn attach_readonly(
        &self,
        engine: &Arc<Engine>,
        infos: &[axo::SessionInfo],
        folder: &Path,
        id: &str,
        attach_id: &str,
        sink: &EventSink<ChatEvent>,
        blocked: Option<ChatBlocked>,
    ) -> Result<bool, ApiError> {
        let (info, root_info) = find_session_and_root(infos, id)?;
        let by_id: HashMap<&str, &axo::SessionInfo> =
            infos.iter().map(|item| (item.id.as_str(), item)).collect();
        {
            let sessions = self.sessions.lock();
            let mut readonly = self.readonly_subscribers.lock();
            self.ensure_open()?;
            // A resume or root open that finished since `load` has already upgraded this list.
            if writable(&sessions, id)
                || (blocked.is_none()
                    && ((info.spawn.is_none() && !self.is_done(id))
                        || root_info.is_some_and(|root| writable(&sessions, &root.id))))
            {
                return Ok(false);
            }
            let subs = readonly.entry(id.to_owned()).or_default();
            subs.retain(|existing| existing.attach_id != attach_id);
            subs.push(ReadonlySubscriber {
                attach_id: attach_id.to_owned(),
                sink: sink.clone(),
                root_id: root_info.map(|root| root.id.clone()),
            });
        }
        // A blocked chat may have no usable folder scope; the app's models still describe it.
        let models = match &blocked {
            None => self.models_for_folder(Some(folder)).await,
            Some(ChatBlocked::FolderMissing { .. }) => Ok(engine.models.clone()),
            Some(ChatBlocked::OpenFailed { .. }) => Ok(self
                .models_for_folder(Some(folder))
                .await
                .unwrap_or_else(|_| engine.models.clone())),
        };
        let state = match models {
            Ok(models) => build_readonly_state(engine, &models, info, root_info, &by_id)
                .await
                .map(|state| ChatState { blocked, ..state }),
            Err(error) => Err(error),
        };
        let mut readonly = self.readonly_subscribers.lock();
        let registered = readonly.get(id).is_some_and(|subs| {
            subs.iter().any(|existing| {
                existing.attach_id == attach_id && live::same_sink(&existing.sink, sink)
            })
        });
        // Resume upgraded this sink to the live session, or close/detach removed it.
        if !registered {
            return Ok(true);
        }
        let sent = state.and_then(|state| {
            sink(ChatEvent::Snapshot {
                state: Box::new(state),
            })
            .map_err(ApiError::Internal)
        });
        if sent.is_err() {
            if let Some(subs) = readonly.get_mut(id) {
                subs.retain(|existing| {
                    existing.attach_id != attach_id || !live::same_sink(&existing.sink, sink)
                });
                if subs.is_empty() {
                    readonly.remove(id);
                }
            }
        }
        sent.map(|()| true)
    }

    pub(crate) async fn resume(&self, folder: &Path, id: &str) -> Result<(), ApiError> {
        self.ensure_open()?;
        // Admitted, so `finish` cannot mark the chat Done again before the mark is cleared.
        let held = loop {
            let Loaded::Live(held) = self.load(folder, id, true).await? else {
                return Err(ApiError::NotFound(
                    "Parent root session no longer exists".into(),
                ));
            };
            if let Some(held) = held.admit() {
                break held;
            }
        };
        let index = self.index();
        let (changed, upgrade_root, upgrade_children) = {
            let sessions = self.sessions.lock();
            if !sessions
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, &held.live))
            {
                return Err(ApiError::NotFound(format!("chat {id}")));
            }
            let root = match &held.root_id {
                Some(root) => Some(
                    sessions
                        .get(root)
                        .ok_or_else(|| ApiError::NotFound(format!("chat {root}")))?,
                ),
                None => None,
            };
            let target = root.unwrap_or(&held.live);
            let changed = match &index {
                Some(index) => index.write_done(&target.id, false)?,
                None => false,
            };
            target.pending_resume.store(false, Ordering::Release);
            let mut readonly = self.readonly_subscribers.lock();
            for live in root.into_iter().chain([&held.live]) {
                for sub in readonly.remove(&live.id).unwrap_or_default() {
                    let _ = live.subscribe(sub.attach_id, sub.sink);
                }
            }
            let upgrade_children = readonly_children_of(&readonly, &target.id);
            drop(readonly);
            self.upgrade_board_locked(target);
            (changed, target.clone(), upgrade_children)
        };
        self.spawn_child_readonly_upgrades(&upgrade_root, upgrade_children);
        if let Some(index) = index.filter(|_| changed) {
            index.emit();
        }
        Ok(())
    }

    /// Upgrades read-only child side-chat subscribers to live child sessions once their root is live.
    fn spawn_child_readonly_upgrades(&self, root_live: &Arc<LiveSession>, child_ids: Vec<String>) {
        if child_ids.is_empty() {
            return;
        }
        let Some(runtime) = self.runtime() else {
            return;
        };
        let service = self.this.clone();
        let folder = root_live.folder.clone();
        runtime.spawn(async move {
            let Some(service) = service.upgrade() else {
                return;
            };
            for child_id in child_ids {
                let has_subs = service
                    .readonly_subscribers
                    .lock()
                    .get(&child_id)
                    .is_some_and(|subs| !subs.is_empty());
                if !has_subs {
                    continue;
                }
                let Ok(Loaded::Live(held)) = service.load(&folder, &child_id, false).await else {
                    continue;
                };
                let sessions = service.sessions.lock();
                if sessions
                    .get(&child_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &held.live))
                {
                    let drained = service
                        .readonly_subscribers
                        .lock()
                        .remove(&child_id)
                        .unwrap_or_default();
                    for sub in drained {
                        let _ = held.subscribe(sub.attach_id, sub.sink);
                    }
                }
            }
        });
    }

    /// Detaches only while `sink` is still the registered one, so a stale
    /// stream cannot remove the subscriber that replaced it under the same id.
    pub(crate) fn detach_sink(&self, id: &str, attach_id: &str, sink: &EventSink<ChatEvent>) {
        {
            let sessions = self.sessions.lock();
            let mut readonly = self.readonly_subscribers.lock();
            if let Some(live) = sessions.get(id) {
                live.unsubscribe(attach_id, sink);
            }
            if let Some(subs) = readonly.get_mut(id) {
                subs.retain(|existing| {
                    existing.attach_id != attach_id || !live::same_sink(&existing.sink, sink)
                });
                if subs.is_empty() {
                    readonly.remove(id);
                }
            }
        }
        self.maybe_unload(id);
    }

    fn resolve_child_job_id(
        &self,
        root_id: &str,
        parent_id: &str,
        child_id: &str,
    ) -> Option<String> {
        let (parent_session, root_session) = {
            let sessions = self.sessions.lock();
            (
                sessions.get(parent_id).map(|live| live.session.clone()),
                sessions.get(root_id).map(|live| live.session.clone()),
            )
        };
        if let Some(job_id) = parent_session.and_then(|parent| {
            parent.jobs().into_iter().find_map(|job| match job.kind {
                axo::JobKind::Child { session_id, .. } if session_id == child_id => Some(job.id),
                _ => None,
            })
        }) {
            return Some(job_id);
        }
        root_session.and_then(|root| {
            root.coordination_snapshot(Some(0)).and_then(|snap| {
                snap.participants
                    .into_iter()
                    .find(|p| p.session_id == child_id)
                    .and_then(|p| p.job_id)
            })
        })
    }

    fn require_idle_root(&self, id: &str, busy_message: &str) -> Result<(), ApiError> {
        if let Some(live) = self.sessions.lock().get(id) {
            if live.root_id.is_some() {
                return Err(ApiError::NotFound(format!("chat {id}")));
            }
            if live.busy() {
                return Err(ApiError::InvalidArgument(busy_message.into()));
            }
        }
        Ok(())
    }

    /// Stops a root chat's run and every running job under it, subagents and their jobs
    /// included, then waits until all of it has settled. Each stop is recorded, so a copy
    /// taken next has nothing to resume. A chat that is not loaded is already settled.
    pub(crate) async fn release(&self, id: &str) -> Result<(), ApiError> {
        const POLL: Duration = Duration::from_millis(100);
        const TIMEOUT: Duration = Duration::from_secs(30);
        // A pending question or review only the user can resolve never settles by waiting.
        const AWAITING_USER: Duration = Duration::from_secs(1);

        let family = |id: &str| -> Result<Vec<Arc<LiveSession>>, ApiError> {
            let sessions = self.sessions.lock();
            let Some(live) = sessions.get(id) else {
                return Ok(Vec::new());
            };
            if live.root_id.is_some() {
                return Err(ApiError::NotFound(format!("chat {id}")));
            }
            Ok(std::iter::once(live)
                .chain(children_of(&sessions, id).map(|child| &sessions[child]))
                .cloned()
                .collect())
        };
        let Some(root) = family(id)?.into_iter().next() else {
            return Ok(());
        };
        root.session.abort();
        let mut stopped = vec![root.session.clone()];
        let mut next = 0;
        while let Some(session) = stopped.get(next).cloned() {
            next += 1;
            for job in session.jobs() {
                if !convert::job_active(job.status) {
                    continue;
                }
                // A running subagent is live, so this does not revive a parked one.
                if let axo::JobKind::Child { session_id, .. } = &job.kind {
                    if let Ok(child) = root.engine.axo.session(session_id).await {
                        stopped.push(child);
                    }
                }
                session.kill_job(&job.id);
            }
        }

        let started = tokio::time::Instant::now();
        let mut awaiting_user = None;
        loop {
            let family = family(id)?;
            let working = stopped.iter().any(|session| {
                session.is_running()
                    || session
                        .jobs()
                        .iter()
                        .any(|job| convert::job_active(job.status))
            });
            if !working && family.iter().all(|live| live.idle_and_unadmitted()) {
                return Ok(());
            }
            if working {
                awaiting_user = None;
            } else if family.iter().any(|live| live.awaits_user()) {
                let since = *awaiting_user.get_or_insert_with(tokio::time::Instant::now);
                if since.elapsed() >= AWAITING_USER {
                    return Err(ApiError::InvalidArgument(
                        "Resolve the chat's pending question or review before moving it".into(),
                    ));
                }
            }
            if started.elapsed() >= TIMEOUT {
                return Err(ApiError::InvalidArgument(
                    "The chat did not stop. Stop it and try again.".into(),
                ));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Marks an idle root chat Done, then unloads it. Per-id `opening` keeps a load from registering
    /// it and the registry lock keeps input from being admitted between the idle check and
    /// the eviction, so subscribers hear `Closed` only once the mark is durable and any
    /// reattach sees a read-only chat. If the mark cannot be written, the chat stays open.
    /// Background work that admitted nothing (title generation) is cancelled with the unload.
    pub(crate) async fn finish(&self, id: &str) -> Result<(), ApiError> {
        let opening = self.lock_opening(id).await;
        let (index, evicted, changed) = {
            let mut sessions = self.sessions.lock();
            if let Some(live) = sessions.get(id) {
                if live.root_id.is_some() {
                    return Err(ApiError::NotFound(format!("chat {id}")));
                }
                let idle = live.idle_and_unadmitted()
                    && children_of(&sessions, id)
                        .all(|child| sessions[child].idle_and_unadmitted());
                if !idle {
                    return Err(ApiError::InvalidArgument(
                        "Stop the chat before marking it done".into(),
                    ));
                }
            }
            let index = self
                .index()
                .ok_or_else(|| ApiError::Internal("session index unavailable".into()))?;
            // An unknown or unloaded child id must not become a durable flag.
            if !index.contains(id)? {
                return Err(ApiError::NotFound(format!("chat {id}")));
            }
            // The index takes only its own locks, so using it under the registry lock is
            // safe; its change event waits until the lock is released.
            let changed = index.write_done(id, true)?;
            let evicted = self.evict_locked(&mut sessions, id, "Session closed", true);
            (index, evicted, changed)
        };
        drop(opening);
        if changed {
            index.emit();
        }
        self.close_readonly(id);
        self.settle_evicted(evicted).await;
        Ok(())
    }

    pub(crate) async fn pack(
        &self,
        folder: &Path,
        id: &str,
        archive: &Path,
    ) -> Result<(), ApiError> {
        self.require_idle_root(id, "Stop the chat before copying it")?;
        let axo = self.axo().await?;
        let infos = axo.list_sessions(folder).await.map_err(axo_error)?;
        let (info, _) = find_session_and_root(&infos, id)?;
        if info.spawn.is_some() {
            return Err(ApiError::NotFound(format!("chat {id}")));
        }
        let size = axo
            .pack_session(&info.path, archive)
            .await
            .map_err(axo_error)?
            .bytes;
        if size > axome_protocol::rpc::MAX_CHAT_ARCHIVE_BYTES {
            let _ = tokio::fs::remove_file(archive).await;
            return Err(crate::errors::chat_too_large_to_copy(size));
        }
        Ok(())
    }

    pub(crate) async fn unpack(
        &self,
        archive: &Path,
        folder: &Path,
    ) -> Result<ChatCopied, ApiError> {
        let unpacked = self
            .axo()
            .await?
            .unpack_session(archive, folder)
            .await
            .map_err(axo_error)?;
        self.schedule_refresh(folder);
        Ok(ChatCopied {
            folder_path: folder.to_string_lossy().into_owned(),
            session_id: unpacked.id,
        })
    }

    pub(crate) async fn close(&self, id: &str) -> Result<(), ApiError> {
        self.close_readonly(id);
        self.close_board(id);
        let evicted = self.evict(id, "Session closed", true);
        self.settle_evicted(evicted).await;
        Ok(())
    }

    fn close_readonly(&self, id: &str) {
        let readonly_subs = self
            .readonly_subscribers
            .lock()
            .remove(id)
            .unwrap_or_default();
        for sub in readonly_subs {
            let _ = (sub.sink)(ChatEvent::Closed {
                message: "Session closed".into(),
                missing: false,
            });
        }
    }

    /// Announces evicted sessions and waits for their retirement.
    async fn settle_evicted(&self, evicted: Vec<Arc<LiveSession>>) {
        if let Some(target) = evicted.last() {
            self.emit_session_membership_change(target);
        }
        for live in &evicted {
            self.wait_retiring(&live.id).await;
        }
        if let Some(root_id) = evicted.last().and_then(|live| live.root_id.as_deref()) {
            self.maybe_unload(root_id);
        }
    }

    pub(crate) async fn prompt(
        &self,
        folder: &Path,
        id: &str,
        request_id: String,
        parts: Vec<ChatPart>,
    ) -> Result<(), ApiError> {
        let held = self.admitted(folder, id).await?;
        held.live.prompt(request_id, parts).await
    }
    pub(crate) async fn steer(
        &self,
        folder: &Path,
        id: &str,
        parts: Vec<ChatPart>,
    ) -> Result<(), ApiError> {
        self.admitted(folder, id)
            .await?
            .session
            .steer(convert::parts_from_wire(parts)?)
            .await
            .map_err(axo_error)
    }
    pub(crate) async fn follow_up(
        &self,
        folder: &Path,
        id: &str,
        parts: Vec<ChatPart>,
    ) -> Result<(), ApiError> {
        self.admitted(folder, id)
            .await?
            .session
            .follow_up(convert::parts_from_wire(parts)?)
            .await
            .map_err(axo_error)
    }
    // ponytail: drops QueuedInput.custom; Axome posts no host messages (Session::post), so nothing custom reaches the queue. Carry it through if that changes.
    pub(crate) async fn withdraw(
        &self,
        folder: &Path,
        id: &str,
        submission_id: String,
    ) -> Result<Vec<ChatPart>, ApiError> {
        let input = self
            .live(folder, id)
            .await?
            .session
            .withdraw(&submission_id)
            .await
            .map_err(axo_error)?;
        Ok(convert::parts_to_wire(&input.parts))
    }
    pub(crate) async fn promote(
        &self,
        folder: &Path,
        id: &str,
        submission_id: String,
    ) -> Result<(), ApiError> {
        self.live(folder, id)
            .await?
            .session
            .promote(&submission_id)
            .await
            .map_err(axo_error)
    }
    /// Stops an active run, waits for it to settle idle, and immediately sends held input.
    pub(crate) async fn send_now(&self, folder: &Path, id: &str) -> Result<(), ApiError> {
        let held = self.live(folder, id).await?;
        held.session.abort();
        if !held.wait_idle().await {
            return Ok(());
        }
        held.session.resume_wakes();
        Ok(())
    }
    pub(crate) async fn abort(&self, folder: &Path, id: &str) -> Result<(), ApiError> {
        self.live(folder, id).await?.session.abort();
        Ok(())
    }
    pub(crate) async fn answer(
        &self,
        folder: &Path,
        id: &str,
        call_id: String,
        answers: Vec<ChatAnswer>,
    ) -> Result<(), ApiError> {
        self.live(folder, id)
            .await?
            .session
            .answer(&call_id, answers.into_iter().map(convert::answer).collect())
            .map_err(axo_error)
    }
    pub(crate) async fn dismiss(
        &self,
        folder: &Path,
        id: &str,
        call_id: String,
    ) -> Result<(), ApiError> {
        let held = self.live(folder, id).await?;
        // Dismissing a review discards the result and leaves the mode.
        if held.review(&call_id).is_some() {
            held.session.set_mode(None).await.map_err(axo_error)
        } else {
            held.session.dismiss(&call_id).map_err(axo_error)
        }
    }
    pub(crate) async fn set_agent(
        &self,
        folder: &Path,
        id: &str,
        agent: Option<String>,
    ) -> Result<(), ApiError> {
        self.live(folder, id)
            .await?
            .session
            .set_agent(agent.as_deref())
            .await
            .map_err(axo_error)
    }
    /// Names the session as the user's choice, keeping its icon. `None` or a blank name clears both:
    /// the first prompt titles the chat again and automatic generation leaves it alone.
    pub(crate) async fn set_title(
        &self,
        folder: &Path,
        id: &str,
        title: Option<String>,
    ) -> Result<(), ApiError> {
        let live = self.live(folder, id).await?;
        let title = title.filter(|title| !title.trim().is_empty());
        let icon = title.as_ref().and_then(|_| live.session.icon());
        live.session
            .set_info(title, icon, axo::NameSource::User)
            .await
            .map(|_| ())
            .map_err(axo_error)
    }

    /// Sets the session's icon, keeping its name and who named it. `None` or a blank icon
    /// clears it. An unnamed session becomes the user's, so automatic generation, which
    /// writes a name and an icon together, leaves the choice alone.
    pub(crate) async fn set_icon(
        &self,
        folder: &Path,
        id: &str,
        icon: Option<String>,
    ) -> Result<(), ApiError> {
        let live = self.live(folder, id).await?;
        let source = live.session.name_source().unwrap_or(axo::NameSource::User);
        live.session
            .set_info(live.session.name(), icon, source)
            .await
            .map(|_| ())
            .map_err(axo_error)
    }

    /// Asks the session's model for a new title and icon, replacing the current ones.
    pub(crate) async fn regenerate_title(&self, folder: &Path, id: &str) -> Result<(), ApiError> {
        self.live(folder, id).await?.live.regenerate_title().await
    }

    /// Selects a mode, then steers any remaining parts so attachments and file chips survive.
    pub(crate) async fn set_mode(
        &self,
        folder: &Path,
        id: &str,
        mode: Option<String>,
        parts: Vec<ChatPart>,
    ) -> Result<(), ApiError> {
        let held = if parts.is_empty() {
            self.live(folder, id).await?
        } else {
            self.admitted(folder, id).await?
        };
        held.session
            .set_mode(mode.as_deref())
            .await
            .map_err(axo_error)?;
        if parts.is_empty() {
            return Ok(());
        }
        held.session
            .steer(convert::parts_from_wire(parts)?)
            .await
            .map_err(axo_error)
    }
    pub(crate) async fn keyword_matches(
        &self,
        folder: &Path,
        id: &str,
        texts: Vec<String>,
    ) -> Result<Vec<Vec<ChatKeywordMatch>>, ApiError> {
        let held = self.live(folder, id).await?;
        Ok(texts
            .iter()
            .map(|text| utf16_matches(text, held.session.keyword_matches(text)))
            .collect())
    }
    pub(crate) async fn accept_result(
        &self,
        folder: &Path,
        id: &str,
        call_id: String,
    ) -> Result<(), ApiError> {
        self.live(folder, id)
            .await?
            .session
            .accept_result(&call_id, axo::AcceptResultOptions::default())
            .await
            .map(drop)
            .map_err(axo_error)
    }
    pub(crate) async fn revise_result(
        &self,
        folder: &Path,
        id: &str,
        call_id: String,
        feedback: String,
    ) -> Result<(), ApiError> {
        if feedback.trim().is_empty() {
            return Err(ApiError::InvalidArgument(
                "Feedback must not be blank".into(),
            ));
        }
        let held = self.live(folder, id).await?;
        held.review(&call_id)
            .ok_or_else(|| ApiError::NotFound("No pending review".into()))?;
        // Requesting changes is an ordinary message; the review stays until the agent yields again.
        held.live
            .prompt(
                format!("revise-{}", uuid::Uuid::new_v4()),
                vec![ChatPart::Text { text: feedback }],
            )
            .await
    }
    pub(crate) async fn background(
        &self,
        folder: &Path,
        id: &str,
        call_id: String,
    ) -> Result<bool, ApiError> {
        Ok(self.live(folder, id).await?.session.background(&call_id))
    }
    pub(crate) async fn kill_job(
        &self,
        folder: &Path,
        id: &str,
        job_id: String,
    ) -> Result<bool, ApiError> {
        Ok(self
            .live(folder, id)
            .await?
            .session
            .kill_job(&job_id)
            .stopping)
    }
    pub(crate) async fn resume_wakes(&self, folder: &Path, id: &str) -> Result<(), ApiError> {
        self.live(folder, id).await?.session.resume_wakes();
        Ok(())
    }
    pub(crate) async fn context_details(
        &self,
        folder: &Path,
        id: &str,
    ) -> Result<ChatContextDetails, ApiError> {
        let live = self.live(folder, id).await?;
        let inspection = live.session.inspect_prompt();
        let prompt = inspection
            .recorded
            .or(inspection.latest_built)
            .unwrap_or_default()
            .into_iter()
            .map(|(name, body)| ChatPromptSection { name, body })
            .collect();
        let inventory = live.session.context_files();
        let context_files = inventory
            .startup
            .into_iter()
            .map(|file| (file, false))
            .chain(
                inventory
                    .projected_nested
                    .into_iter()
                    .map(|file| (file, true)),
            )
            .map(|(file, nested)| ChatContextFile {
                path: convert::display_path(&file.path, folder),
                content: file.content,
                nested,
            })
            .collect();
        Ok(ChatContextDetails {
            prompt,
            context_files,
        })
    }

    /// Lists the session's `local://` files, live or closed.
    pub(crate) async fn local_files(
        &self,
        folder: &Path,
        id: &str,
    ) -> Result<ChatLocalFiles, ApiError> {
        let schemes = self.schemes(folder, id).await?;
        let schemes = schemes.get();
        let Some(url) = schemes.exact("local://") else {
            return Ok(ChatLocalFiles::default());
        };
        let root = match schemes
            .resolve(&url)
            .await
            .map_err(|error| ApiError::InvalidArgument(error.to_string()))?
        {
            axo::schemes::Target::File { path, .. } => path,
            axo::schemes::Target::Virtual => return Ok(ChatLocalFiles::default()),
        };
        tokio::task::spawn_blocking(move || {
            fn walk(root: &Path, dir: &Path, out: &mut Vec<ChatLocalFile>) -> Result<(), ApiError> {
                let io = |path: &Path, err: std::io::Error| {
                    ApiError::Io(format!("{}: {err}", path.display()))
                };
                // `local://` exists only after the first write, and a running agent may
                // delete a directory mid-walk.
                let entries = match std::fs::read_dir(dir) {
                    Ok(entries) => entries,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(err) => return Err(io(dir, err)),
                };
                for entry in entries {
                    let entry = entry.map_err(|err| io(dir, err))?;
                    let path = entry.path();
                    let meta = match entry.metadata() {
                        Ok(meta) => meta,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => return Err(io(&path, err)),
                    };
                    if meta.is_dir() {
                        walk(root, &path, out)?;
                    } else if let Ok(rel) = path.strip_prefix(root) {
                        out.push(ChatLocalFile {
                            path: rel.to_string_lossy().replace('\\', "/"),
                            size: meta.len(),
                        });
                    }
                }
                Ok(())
            }
            // Canonical so ledger paths (always canonical) can be matched against it.
            let root = std::fs::canonicalize(&root).unwrap_or(root);
            let mut files = Vec::new();
            walk(&root, &root, &mut files)?;
            files.sort_by(|a, b| a.path.cmp(&b.path));
            Ok(ChatLocalFiles {
                root: root.to_string_lossy().into_owned(),
                files,
            })
        })
        .await
        .map_err(|error| ApiError::Internal(format!("listing local files failed: {error}")))?
    }

    async fn closed_info(
        &self,
        axo: &Axo,
        folder: &Path,
        id: &str,
    ) -> Result<axo::SessionInfo, ApiError> {
        axo.list_sessions(folder)
            .await
            .map_err(axo_error)?
            .into_iter()
            .find(|info| info.id == id)
            .ok_or_else(|| ApiError::NotFound(format!("axo session {id}")))
    }

    /// The session's scheme table: the live session's, or a read-only one for a closed session.
    async fn schemes(&self, folder: &Path, id: &str) -> Result<SessionSchemes, ApiError> {
        match self.target(folder, id).await? {
            SessionTarget::Live(live) => Ok(SessionSchemes::Live(live)),
            SessionTarget::Closed(axo, path) => {
                let host_schemes = self.host_schemes(folder);
                Ok(SessionSchemes::Closed(
                    axo.schemes(&path, Some(project_access(folder)), &host_schemes)
                        .await
                        .map_err(axo_error)?,
                ))
            }
        }
    }

    async fn target(&self, folder: &Path, id: &str) -> Result<SessionTarget, ApiError> {
        if let Some(live) = self.sessions.lock().get(id).cloned() {
            if live.folder != folder {
                return Err(ApiError::NotFound(format!("axo session {id}")));
            }
            return Ok(SessionTarget::Live(live));
        }
        let axo = self.axo().await?;
        let info = self.closed_info(&axo, folder, id).await?;
        Ok(SessionTarget::Closed(axo, info.path))
    }

    pub(crate) async fn nested_calls(
        &self,
        folder: &Path,
        id: &str,
        root_call_id: String,
    ) -> Result<Vec<ChatNestedToolCall>, ApiError> {
        match self.target(folder, id).await? {
            SessionTarget::Live(live) => Ok(live.nested_calls(&root_call_id)),
            SessionTarget::Closed(axo, path) => {
                let (_, entries) = axo.open_session_read(&path).await.map_err(axo_error)?;
                let branch = convert::branch(&entries);
                Ok(convert::nested_calls(&entries, &branch, &root_call_id))
            }
        }
    }

    pub(crate) async fn watch_job(
        &self,
        folder: &Path,
        id: &str,
        attach_id: String,
        job_id: Option<String>,
    ) -> Result<Option<ChatJobOutput>, ApiError> {
        let live_opt = self.sessions.lock().get(id).cloned();
        let Some(job_id) = job_id else {
            if let Some(live) = live_opt {
                live.unwatch_job(&attach_id);
            }
            return Ok(None);
        };
        if let Some(live) = &live_opt {
            if live.folder != folder {
                return Err(ApiError::NotFound(format!("axo session {id}")));
            }
            let output = live
                .command_job(&job_id)
                .ok_or_else(|| ApiError::NotFound(format!("command job {job_id}")))?;
            if let Some(out) = live.watch_command(attach_id, job_id.clone()).await? {
                return Ok(Some(out));
            }
            return Self::read_out_tail(live.session.schemes(), job_id, output).await;
        }
        let axo = self.axo().await?;
        let info = self.closed_info(&axo, folder, id).await?;
        let (header, entries) = axo.open_session_read(&info.path).await.map_err(axo_error)?;
        let output = axo::jobs_from_entries(&header, &entries)
            .into_iter()
            .find_map(|job| match job.kind {
                axo::JobKind::Command { output, .. } | axo::JobKind::Script { output, .. }
                    if job.id == job_id =>
                {
                    Some(output)
                }
                _ => None,
            })
            .ok_or_else(|| ApiError::NotFound(format!("command job {job_id}")))?;
        let schemes = axo
            .schemes(&info.path, Some(project_access(folder)), &[])
            .await
            .map_err(axo_error)?;
        Self::read_out_tail(&schemes, job_id, output).await
    }

    async fn read_out_tail(
        schemes: &axo::Schemes,
        job_id: String,
        output: u64,
    ) -> Result<Option<ChatJobOutput>, ApiError> {
        // axo creates the output file when the command starts, so a missing one means
        // its retained output was lost.
        fn unavailable() -> ChatJobOutput {
            ChatJobOutput {
                chunks: Vec::new(),
                capture_failed: true,
                truncated: false,
                done: true,
            }
        }

        let Some(path) = schemes.outputs().find(output) else {
            return Ok(Some(unavailable()));
        };
        let output = match axo::CommandOutput::open(job_id.clone(), output, &path) {
            Ok(output) => output,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Some(unavailable()));
            }
            Err(err) => return Err(ApiError::Io(format!("{}: {err}", path.display()))),
        };
        let (progress, truncated, chunks, _) = live::read_tail(&output).await?;
        Ok(Some(ChatJobOutput {
            chunks,
            capture_failed: progress.capture_failed,
            truncated,
            done: true,
        }))
    }
    pub(crate) async fn run_command(
        &self,
        folder: &Path,
        id: &str,
        name: String,
        args: serde_json::Value,
    ) -> Result<(), ApiError> {
        let live = self.live(folder, id).await?;
        let command = if live.session.commands().iter().any(|command| {
            command.name == name && matches!(command.kind, axo::CommandKind::Registered { .. })
        }) {
            let text = args
                .as_object()
                .filter(|object| object.len() == 1)
                .and_then(|object| object.get("args"))
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    ApiError::InvalidArgument(
                        "Registered command arguments must be an object containing only a string 'args' field".into(),
                    )
                })?;
            axo::Command::Registered {
                name,
                args: text.trim().to_owned(),
            }
        } else {
            axo::Command::decode(&name, args).map_err(axo_error)?
        };
        // An explicit pick of a model this session can use.
        let picked = match &command {
            axo::Command::Model { model } => live
                .session
                .config()
                .settings
                .resolve_target(&live.models, live.engine.axo.drivers(), model)
                .ok()
                .and_then(|choice| choice.target)
                .map(|_| model.clone()),
            _ => None,
        };
        live.run_command(command).await?;
        if let Some(model) = picked {
            self.adopt_default_model(&model);
        }
        Ok(())
    }

    pub(crate) async fn resolve_link(
        &self,
        folder: &Path,
        id: &str,
        url: String,
    ) -> Result<ChatLinkTarget, ApiError> {
        let schemes = self.schemes(folder, id).await?;
        let is_closed = matches!(schemes, SessionSchemes::Closed(_));
        let raw_url = url.clone();
        let schemes = schemes.get();
        let Some(url) = schemes.exact(&url) else {
            return Ok(ChatLinkTarget::Unhandled);
        };
        let resolved = match schemes.resolve(&url).await {
            Ok(target) => target,
            Err(error) => {
                if is_closed {
                    if let Some(target) = self.resolve_bundled_skill_link(&raw_url).await? {
                        return Ok(target);
                    }
                }
                return Err(ApiError::InvalidArgument(error.to_string()));
            }
        };
        match resolved {
            axo::schemes::Target::File { path, writable } => {
                let metadata = tokio::fs::metadata(&path)
                    .await
                    .map_err(|error| ApiError::NotFound(format!("{}: {error}", path.display())))?;
                Ok(ChatLinkTarget::File {
                    path: path.to_string_lossy().into_owned(),
                    is_dir: metadata.is_dir(),
                    read_only: !writable,
                })
            }
            axo::schemes::Target::Virtual => {
                let text = schemes
                    .read(&url)
                    .await
                    .map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
                Ok(ChatLinkTarget::Virtual { text })
            }
        }
    }

    async fn resolve_bundled_skill_link(
        &self,
        raw_url: &str,
    ) -> Result<Option<ChatLinkTarget>, ApiError> {
        let Some(rest) = raw_url.trim().strip_prefix("skill://") else {
            return Ok(None);
        };
        let (name, subpath) = match rest.split_once('/') {
            Some((n, sub)) => (n, Some(sub)),
            None => (rest, None),
        };
        if name.is_empty() {
            return Ok(None);
        }
        let engine = self.engine().await?;
        let Some(skill) = engine.bundled_skills.iter().find(|s| s.name == name) else {
            return Ok(None);
        };
        let Some(skill_dir) = skill.path.parent() else {
            return Ok(None);
        };
        let target_path = match subpath {
            None => skill.path.clone(),
            Some("") => skill_dir.to_path_buf(),
            Some(rel) => {
                let rel_path = Path::new(rel);
                if rel_path.is_absolute()
                    || rel_path.components().any(|c| {
                        matches!(
                            c,
                            std::path::Component::ParentDir
                                | std::path::Component::RootDir
                                | std::path::Component::Prefix(_)
                        )
                    })
                {
                    return Ok(None);
                }
                skill_dir.join(rel_path)
            }
        };
        let canonical_dir = tokio::fs::canonicalize(skill_dir)
            .await
            .map_err(|error| ApiError::NotFound(format!("{}: {error}", skill_dir.display())))?;
        let canonical_target = tokio::fs::canonicalize(&target_path)
            .await
            .map_err(|error| ApiError::NotFound(format!("{}: {error}", target_path.display())))?;
        if !canonical_target.starts_with(&canonical_dir) {
            return Ok(None);
        }
        let metadata = tokio::fs::metadata(&canonical_target)
            .await
            .map_err(|error| {
                ApiError::NotFound(format!("{}: {error}", canonical_target.display()))
            })?;
        Ok(Some(ChatLinkTarget::File {
            path: canonical_target.to_string_lossy().into_owned(),
            is_dir: metadata.is_dir(),
            read_only: true,
        }))
    }
    /// The persisted tree of session `id`, verified to belong to `folder`. Synchronous file
    /// I/O: call it from a blocking thread.
    pub(crate) fn tree(
        &self,
        folder: &Path,
        id: &str,
    ) -> Result<Option<ChatTreeJournal>, ApiError> {
        self.ensure_open()?;
        let held = self
            .held(folder, id, false)?
            .map(|held| held.session.path().to_owned());
        Ok(tree::read(
            held.as_deref(),
            &engine::sessions_root(&self.dirs),
            folder,
            id,
        ))
    }

    pub(crate) async fn navigate(
        &self,
        folder: &Path,
        id: &str,
        entry_id: Option<String>,
    ) -> Result<(), ApiError> {
        self.live(folder, id)
            .await?
            .session
            .navigate(entry_id.map(EntryId::from))
            .await
            .map_err(axo_error)
    }
    pub(crate) async fn select_branch(
        &self,
        folder: &Path,
        id: &str,
        entry_id: String,
    ) -> Result<(), ApiError> {
        let live = self.live(folder, id).await?;
        let target = live.select_branch_target(&entry_id)?;
        live.session.navigate(Some(target)).await.map_err(axo_error)
    }
    pub(crate) async fn fork(
        &self,
        folder: &Path,
        id: &str,
        entry_id: String,
    ) -> Result<ChatForkInfo, ApiError> {
        let live = self.live(folder, id).await?;
        let _opening = self.lock_opening(id).await;
        let (owner, folder_guard) = {
            let state = live.engine.extensions.mutation.lock().await;
            self.ensure_open()?;
            let owner = live
                .engine
                .extensions
                .recorded_owner(&state, &live.extension_owner)?;
            let folder_guard = self.track_opening_folder(&live.extension_owner);
            (owner, folder_guard)
        };
        let fork = live
            .session
            .fork(&EntryId::from(entry_id))
            .await
            .map_err(axo_error)?;
        let session = {
            let _state = live.engine.extensions.mutation.lock().await;
            self.register(
                folder.to_owned(),
                Arc::new(fork.session),
                Registration::Root,
                live.engine.clone(),
                (live.extension_owner.clone(), live.models.clone()),
                Some(owner),
            )
            .await?
        };
        drop(folder_guard);
        self.schedule_refresh(folder);
        Ok(ChatForkInfo {
            session_id: session.id.clone(),
            editable: fork.editable.as_deref().map(convert::parts_to_wire),
            outcome: convert::fork_outcome(fork.outcome),
        })
    }

    pub(crate) fn reload_exec_env(&self, folder: Option<&Path>) {
        let Some(runtime) = self.runtime() else {
            return;
        };
        for live in self
            .sessions
            .lock()
            .values()
            .filter(|live| folder.is_none_or(|folder| live.folder == folder))
        {
            let session = live.session.clone();
            runtime.spawn(async move {
                session.reload_exec_env().await;
            });
        }
    }

    pub(crate) fn list_history(
        &self,
        folder: &Path,
    ) -> Result<(Vec<history::HistoryRow>, usize), String> {
        Ok(history::summarize(
            self.history_infos(Some(folder.to_owned()))?,
            folder,
        ))
    }

    pub(crate) fn list_all_history(
        &self,
    ) -> Result<Vec<(PathBuf, Vec<history::HistoryRow>, usize)>, String> {
        Ok(history::summarize_all(self.history_infos(None)?))
    }

    fn history_infos(&self, folder: Option<PathBuf>) -> Result<Vec<axo::SessionInfo>, String> {
        self.ensure_open().map_err(|e| e.to_string())?;
        let runtime = self.runtime().ok_or("axo has no runtime")?;
        let store = self.store.clone();
        // Index workers can outlive runtime shutdown. Keep timer/IO futures owned
        // by the runtime so shutdown cancels them; only block on their join here.
        let listing = runtime.spawn(async move {
            match folder {
                Some(folder) => store.list(&folder).await,
                None => store.list_all().await,
            }
            .map_err(axo_error)
        });
        runtime
            .block_on(listing)
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }

    pub(crate) fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        self.readonly_subscribers.lock().clear();
        self.shutdown_boards();
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .drain()
            .map(|(_, live)| {
                live.abort_relay();
                live
            })
            .collect();
        if sessions.iter().any(|live| live.is_listed()) {
            self.emit_active_work();
        }
        let retiring: Vec<_> = self.retiring.lock().drain().map(|(_, slot)| slot).collect();
        let Some(runtime) = self.runtime.get().cloned() else {
            return;
        };
        let service = self.this.upgrade();
        let browser = Arc::clone(&self.browser);
        let memory = Arc::clone(&self.memory);
        let result = std::thread::spawn(move || {
            runtime.block_on(async move {
                let mut extensions_engine = None;
                if let Some(service) = service {
                    let (models_watch, browser_relay, engine) = {
                        let mut slot = service.slot.lock();
                        (
                            slot.models_watch.take(),
                            slot.browser_relay.take(),
                            service.built.get().cloned(),
                        )
                    };
                    extensions_engine = engine;
                    if let Some(task) = models_watch {
                        task.abort();
                        let _ = task.await;
                    }
                    if let Some(task) = browser_relay {
                        task.abort();
                    }
                    service.login_stop().await;
                    if let Some(engine) = &extensions_engine {
                        engine.pi.shutdown().await;
                        engine.agy.shutdown(&engine.axo).await;
                    }
                }
                let mut tasks = tokio::task::JoinSet::new();
                for live in sessions {
                    tasks.spawn(async move {
                        live.release().await;
                    });
                }
                for slot in retiring {
                    tasks.spawn(async move {
                        if let Some(task) = slot.lock().await.take() {
                            if let Err(error) = task.await {
                                tracing::warn!(%error, "axo retiring session task failed");
                            }
                        }
                    });
                }
                tokio::time::timeout(Duration::from_secs(10), async {
                    // Awaited here, not spawned: with no capture queue it returns at once,
                    // so a shutdown with nothing to release never needs the runtime to schedule.
                    memory.stop_capture().await;
                    while let Some(result) = tasks.join_next().await {
                        if let Err(error) = result {
                            tracing::warn!(%error, "axo shutdown task failed");
                        }
                    }
                    if let Some(engine) = extensions_engine {
                        engine.extensions.shutdown().await;
                    }
                    browser.shutdown().await;
                })
                .await
            })
        })
        .join();
        match result {
            Ok(Ok(())) => {}
            Ok(Err(_)) => tracing::warn!("axo shutdown timed out"),
            Err(_) => tracing::warn!("axo shutdown thread panicked"),
        }
    }

    #[cfg(test)]
    pub(crate) fn loaded(&self) -> usize {
        self.sessions.lock().len()
    }
}

fn root_of<'a>(
    by_id: &HashMap<&str, &'a axo::SessionInfo>,
    info: &'a axo::SessionInfo,
) -> Option<&'a axo::SessionInfo> {
    let mut parent = info.spawn.as_ref()?.parent_session_id.as_str();
    for _ in 0..by_id.len() {
        let &ancestor = by_id.get(parent)?;
        match &ancestor.spawn {
            Some(spawn) => parent = &spawn.parent_session_id,
            None => return Some(ancestor),
        }
    }
    None
}

fn readonly_children_of(
    readonly: &HashMap<String, Vec<ReadonlySubscriber>>,
    root_id: &str,
) -> Vec<String> {
    readonly
        .iter()
        .filter(|(_, subs)| {
            subs.iter()
                .any(|sub| sub.root_id.as_deref() == Some(root_id))
        })
        .map(|(child_id, _)| child_id.clone())
        .collect()
}

fn find_session_and_root<'a>(
    infos: &'a [axo::SessionInfo],
    id: &str,
) -> Result<(&'a axo::SessionInfo, Option<&'a axo::SessionInfo>), ApiError> {
    let by_id: HashMap<&str, &axo::SessionInfo> =
        infos.iter().map(|info| (info.id.as_str(), info)).collect();
    let info = *by_id
        .get(id)
        .ok_or_else(|| ApiError::NotFound(format!("axo session {id}")))?;
    Ok((info, root_of(&by_id, info)))
}

fn subtree_usage<'a>(
    axo: &'a Axo,
    path: &'a Path,
    infos_by_id: &'a HashMap<&'a str, &'a axo::SessionInfo>,
    depth: usize,
    permits: &'a tokio::sync::Semaphore,
) -> std::pin::Pin<Box<dyn Future<Output = axo_ai::Usage> + Send + 'a>> {
    Box::pin(async move {
        // The permit covers only this read, so nested levels cannot starve each other.
        let read = {
            let _permit = permits.acquire().await.ok();
            axo.open_session_read(path).await.map_err(axo_error)
        };
        let (header, entries) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "child transcript unreadable; tree usage is partial");
                return axo_ai::Usage::default();
            }
        };
        let mut usage = convert::entries_usage(&entries);
        if depth < 8 {
            usage += &children_usage(axo, &header.id, &entries, infos_by_id, depth, permits).await;
        }
        usage
    })
}

fn children_usage<'a>(
    axo: &'a Axo,
    session_id: &'a str,
    entries: &'a [axo::store::SeqEntry],
    infos_by_id: &'a HashMap<&'a str, &'a axo::SessionInfo>,
    depth: usize,
    permits: &'a tokio::sync::Semaphore,
) -> std::pin::Pin<Box<dyn Future<Output = axo_ai::Usage> + Send + 'a>> {
    Box::pin(async move {
        let children = entries.iter().filter_map(|seq| match &*seq.entry {
            Entry::ChildStart {
                session_id: owner_id,
                child_session_id,
                child_path,
                ..
            } if owner_id == session_id => Some(
                infos_by_id
                    .get(child_session_id.as_str())
                    .map(|info| info.path.as_path())
                    .unwrap_or(child_path.as_path()),
            ),
            _ => None,
        });
        let reads = children.map(|path| subtree_usage(axo, path, infos_by_id, depth + 1, permits));
        let mut usage = axo_ai::Usage::default();
        for child in futures_util::future::join_all(reads).await {
            usage += &child;
        }
        usage
    })
}

async fn build_readonly_state(
    engine: &Engine,
    registry: &axo_ai::Models,
    info: &axo::SessionInfo,
    root_info: Option<&axo::SessionInfo>,
    infos_by_id: &HashMap<&str, &axo::SessionInfo>,
) -> Result<ChatState, ApiError> {
    let (header, entries) = engine
        .axo
        .open_session_read(&info.path)
        .await
        .map_err(axo_error)?;
    let projection = axo::store::project(&entries, None);
    let path = projection.path();
    let backend = projection.backend.as_ref().unwrap_or(&header.backend);
    let model = projection.model.clone();
    let thinking = projection.thinking.unwrap_or(ThinkingLevel::Off);
    let tier = projection.tier.unwrap_or(ServiceTier::Standard);
    let definition = model
        .as_deref()
        .and_then(|selector| engine::model(registry, selector));
    let window = definition
        .as_ref()
        .map(|model| model.context_window)
        .or(projection.context_window)
        .unwrap_or(0);
    let effective = definition
        .as_ref()
        .map_or(ServiceTier::Standard, |model| model.effective_tier(tier));
    let setup = ChatSetup {
        agent: projection.agent.clone(),
        mode: projection.mode.clone(),
        model,
        thinking: Some(convert::thinking_to_wire(thinking)),
        service_tier: Some(convert::service_tier_to_wire(tier)),
        applied_service_tier: Some(convert::service_tier_to_wire(effective)),
    };
    let mut tree_usage = convert::entries_usage(&entries);
    let permits = tokio::sync::Semaphore::new(8);
    tree_usage +=
        &children_usage(&engine.axo, &header.id, &entries, infos_by_id, 0, &permits).await;
    let has_children = entries
        .iter()
        .any(|s| matches!(*s.entry, Entry::ChildStart { .. }));
    let stats = convert::stats(
        &entries,
        path,
        window,
        None,
        has_children.then_some(&tree_usage),
    );
    let jobs: Vec<ChatJob> = axo::jobs_from_entries(&header, &entries)
        .iter()
        .map(|j| convert::job(j, true))
        .collect();
    let is_child = header.spawn.is_some();
    let root_session_id = is_child
        .then(|| {
            root_info
                .map(|r| r.id.clone())
                .or_else(|| header.spawn.as_ref().map(|s| s.root_id().to_owned()))
        })
        .flatten();
    let child_meta = match &header.spawn {
        Some(spawn) => {
            let job_id = if spawn.team.is_some() || spawn.name.is_some() {
                None
            } else if let Some(root) = root_info {
                let root_path = root.path.clone();
                let child_id = info.id.clone();
                tokio::task::spawn_blocking(move || {
                    axo::load_coordination(&root_path, Some(0))
                        .ok()
                        .and_then(|snap| {
                            snap.participants
                                .into_iter()
                                .find(|p| p.session_id == child_id)
                                .and_then(|p| p.job_id)
                        })
                })
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            Some(convert::child_meta(spawn, job_id))
        }
        None => None,
    };
    Ok(ChatState {
        session_id: info.id.clone(),
        entries: convert::path_entries(&entries, path),
        streaming: None,
        live: ChatLive {
            title: convert::title(&entries),
            running: false,
            maintenance: None,
            icon: info.icon.clone(),
            selected: setup.clone(),
            effective: setup,
            tools: Vec::new(),
            nested_calls: Vec::new(),
            queue: Vec::new(),
            questions: Vec::new(),
            retry: None,
            stats,
            auto_paused: false,
            jobs,
            reviews: Vec::new(),
            artifact_approvals: Vec::new(),
            files_revision: 0,
            available_models: Vec::new(),
            available_thinking: Vec::new(),
        },
        toolbox: ChatToolbox::default(),
        commands: Vec::new(),
        tool_origins: BTreeMap::new(),
        extension_diagnostics: Vec::new(),
        session_tools: Vec::new(),
        read_only: true,
        blocked: None,
        is_child,
        root_session_id,
        child_meta,
        backend: convert::backend(backend),
        capabilities: ChatCapabilities::default(),
    })
}

struct Held<'a> {
    service: &'a AxoService,
    live: Arc<LiveSession>,
    /// Also counted in the session's admissions; see `admit`.
    admitted: bool,
}

impl Held<'_> {
    /// Admits input to the session if it is still registered. Checked under the registry
    /// lock `finish` holds from its idle check to the eviction, so Done either sees this
    /// admission and refuses, or already evicted the session and this returns `None`.
    fn admit(mut self) -> Option<Self> {
        let registered = {
            let sessions = self.service.sessions.lock();
            let registered = sessions
                .get(&self.live.id)
                .is_some_and(|live| Arc::ptr_eq(live, &self.live));
            if registered {
                self.live.admit();
            }
            registered
        };
        self.admitted = registered;
        registered.then_some(self)
    }
}

impl Deref for Held<'_> {
    type Target = LiveSession;

    fn deref(&self) -> &Self::Target {
        &self.live
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if self.admitted {
            self.live.unadmit();
        }
        self.live.unpin();
        self.service.maybe_unload(&self.live.id);
    }
}
