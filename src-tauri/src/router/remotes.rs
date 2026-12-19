use super::{
    target::{remote_error, Target, LOCAL},
    LocalServiceStatus, RouterInner, WorkspaceRouter,
};
use crate::host_events::DesktopEvent;
use crate::host_events::EventSink;
use axome_client::{Fingerprint, Identity, RemoteClient};
use axome_protocol::errors::ApiError;
use axome_protocol::{
    active_work::ActiveWorkSnapshot,
    rpc::{EventFrame, HostEventWire, Reply, Request},
    settings::{
        EffectiveSettingsPayload, RemoteSettings, SettingsDiagnostic, SettingsOrigin,
        WindowSettings,
    },
};
use futures_util::StreamExt;
use parking_lot::Mutex;
use std::{
    collections::{BTreeMap, HashMap},
    str::FromStr,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{sync::Mutex as AsyncMutex, task::JoinHandle, time::sleep};

fn validate_server_name(name: &str) -> Result<(), ApiError> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ApiError::InvalidArgument(
            "Server name must match [A-Za-z0-9_-]+".into(),
        ));
    }
    Ok(())
}

pub(super) struct CachedRemote {
    pub(super) config: Option<RemoteSettings>,
    pub(super) client: Arc<RemoteClient>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RemoteStatus {
    pub connected: bool,
    pub last_error: Option<String>,
    pub state: String,
}

impl Default for RemoteStatus {
    fn default() -> Self {
        Self {
            connected: false,
            last_error: None,
            state: "disconnected".into(),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct FolderClaim {
    dirs_by_owner: HashMap<String, Vec<String>>,
    pub(super) git: bool,
}

impl FolderClaim {
    fn watch_dirs(&self) -> Vec<String> {
        let mut dirs: Vec<_> = self.dirs_by_owner.values().flatten().cloned().collect();
        dirs.sort_unstable();
        dirs.dedup();
        dirs
    }
}

pub(super) struct RemoteSlot {
    pub(super) cached: AsyncMutex<Option<CachedRemote>>,
    pub(super) claims: Mutex<HashMap<String, FolderClaim>>,
    pub(super) claim_restore: AsyncMutex<()>,
    pub(super) events: Mutex<Option<JoinHandle<()>>>,
    pub(super) status: Mutex<RemoteStatus>,
}

impl RemoteSlot {
    pub(super) fn new() -> Self {
        Self {
            cached: AsyncMutex::new(None),
            claims: Mutex::new(HashMap::new()),
            claim_restore: AsyncMutex::new(()),
            events: Mutex::new(None),
            status: Mutex::new(RemoteStatus::default()),
        }
    }

    pub(super) fn stop_events(&self) {
        if let Some(task) = self.events.lock().take() {
            task.abort();
        }
    }
}

impl Drop for RemoteSlot {
    fn drop(&mut self) {
        if let Some(cached) = self.cached.get_mut().take() {
            cached.client.close();
        }
        if let Some(task) = self.events.get_mut().take() {
            task.abort();
        }
    }
}

type RemoteConfigs = BTreeMap<String, RemoteSettings>;

#[derive(Default)]
pub(super) struct SettingsCache {
    // Open routing runs synchronously and must not wait for an in-flight RPC.
    window: Mutex<WindowSettings>,
    remotes: AsyncMutex<Option<Arc<RemoteConfigs>>>,
}

impl WorkspaceRouter {
    pub fn window_settings(&self) -> WindowSettings {
        self.inner.settings.window.lock().clone()
    }

    /// Remove the old document's entries before a reload can reuse its label.
    pub(crate) fn release_watch_owner(&self, owner: &str) {
        for (server, slot) in self.inner.remotes.lock().iter() {
            for (folder, claim) in slot.claims.lock().iter_mut() {
                if claim.dirs_by_owner.remove(owner).is_none() {
                    continue;
                }
                let inner = Arc::clone(&self.inner);
                let slot = Arc::clone(slot);
                let server = server.clone();
                let folder = folder.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = inner.sync_watch_dirs(&server, &slot, folder).await {
                        tracing::warn!(%server, %error, "explorer watch release failed");
                    }
                });
            }
        }
    }

    pub(crate) async fn release_folder_watch(
        &self,
        owner: &str,
        folder: &str,
    ) -> Result<(), ApiError> {
        let target = Target::parse(folder)?;
        let path = Target::normalize_remote_path(target.host_path())?;
        let server = target.server();
        let slot = self.inner.slot(server);
        let removed = slot
            .claims
            .lock()
            .get_mut(&path)
            .is_some_and(|claim| claim.dirs_by_owner.remove(owner).is_some());
        if removed {
            self.inner.sync_watch_dirs(server, &slot, path).await?;
        }
        Ok(())
    }

    pub async fn active_work_servers(&self) -> Result<Vec<String>, ApiError> {
        Ok(self.inner.remote_configs().await?.keys().cloned().collect())
    }

    /// Each authority has its own request and deadline. `None` means no observation,
    /// not an empty host. Listing does not initiate a connection.
    pub async fn active_work_list(
        &self,
        server: Option<&str>,
    ) -> Result<Option<ActiveWorkSnapshot>, ApiError> {
        let server = server.unwrap_or(LOCAL);
        let config = if server == LOCAL {
            None
        } else {
            let Some(config) = self.inner.remote_configs().await?.get(server).cloned() else {
                return Ok(None);
            };
            Some(config)
        };
        let slot = self.inner.remotes.lock().get(server).cloned();
        let Some(slot) = slot else {
            return Ok(None);
        };
        let client = slot
            .cached
            .lock()
            .await
            .as_ref()
            .filter(|entry| entry.config == config && !entry.client.is_closed())
            .map(|entry| Arc::clone(&entry.client));
        let Some(client) = client else {
            return Ok(None);
        };
        let mut snapshot = client
            .call_as(None, &Request::ActiveWorkList {}, Reply::active_work_list)
            .await
            .map_err(|error| remote_error(server, error))?;
        if client.is_closed() {
            return Ok(None);
        }
        for chat in &mut snapshot.chats {
            chat.folder_path = Target::remote_uri(server, &chat.folder_path);
        }
        for terminal in &mut snapshot.terminals {
            terminal.folder_path = Target::remote_uri(server, &terminal.folder_path);
        }
        Ok(Some(snapshot))
    }

    /// Connect to just this paired authority without opening a folder.
    pub async fn reconnect_remote(&self, server: &str) -> Result<(), ApiError> {
        self.inner.client(server).await?;
        self.inner.ensure_events(server, &self.inner.slot(server));
        Ok(())
    }

    pub async fn remote_status(&self, server: &str) -> Result<RemoteStatus, ApiError> {
        if !self.inner.remote_configs().await?.contains_key(server) {
            return Err(ApiError::NotFound(format!(
                "Unknown remote server `{server}`"
            )));
        }
        let slot = self.inner.slot(server);
        let cached = slot.cached.lock().await;
        if let Some(cached) = cached.as_ref() {
            if let Some(error) = cached.client.connection().close_reason() {
                self.inner
                    .set_status(server, RemoteStatus::error(error.to_string()));
            }
        }
        let status = slot.status.lock().clone();
        Ok(status)
    }

    pub async fn pair_remote(
        &self,
        link: &str,
        name: &str,
        replace: bool,
    ) -> Result<RemoteSettings, ApiError> {
        validate_server_name(name)?;
        let link = link
            .parse::<axome_protocol::pairing::PairLink>()
            .map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
        let _guard = self.inner.remote_management.lock().await;
        let expected = self.settings_get_effective(None).await?.settings.remotes;
        if expected.contains_key(name) != replace {
            return Err(ApiError::InvalidArgument(if replace {
                format!("Remote `{name}` no longer exists; use Pair instead")
            } else {
                format!("Remote `{name}` already exists; use Re-pair instead")
            }));
        }
        let identity = self.inner.client_identity().await?;
        let fingerprint = Fingerprint::from_str(&link.fingerprint)
            .map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
        let client = RemoteClient::connect_host(
            &self.inner.endpoint,
            &link.address(),
            identity,
            fingerprint,
        )
        .await
        .map_err(|error| remote_error(name, error))?;
        if let Err(error) = client.pair(&link.token, name).await {
            client.close();
            return Err(remote_error(name, error));
        }
        let entry = RemoteSettings {
            address: link.address(),
            fingerprint: link.fingerprint,
        };
        let mut remotes = expected.clone();
        remotes.insert(name.to_owned(), entry.clone());
        if let Err(error) = self.settings_replace_remotes(expected, remotes).await {
            client.close();
            return Err(error);
        }
        *self.inner.settings.remotes.lock().await = None;
        let slot = self.inner.slot(name);
        let client = Arc::new(client);
        let mut cached = slot.cached.lock().await;
        if let Some(old) = cached.replace(CachedRemote {
            config: Some(entry.clone()),
            client: Arc::clone(&client),
        }) {
            old.client.close();
        }
        self.inner.observe_client(name, &slot, &client);
        self.inner.ensure_events(name, &slot);
        Ok(entry)
    }

    pub async fn change_remote(&self, server: &str, name: Option<&str>) -> Result<(), ApiError> {
        if let Some(name) = name {
            validate_server_name(name)?;
        }
        let _guard = self.inner.remote_management.lock().await;
        let expected = self.settings_get_effective(None).await?.settings.remotes;
        if name.is_some_and(|name| expected.contains_key(name)) {
            return Err(ApiError::InvalidArgument(
                "Remote name already exists".into(),
            ));
        }
        let mut remotes = expected.clone();
        let entry = remotes
            .remove(server)
            .ok_or_else(|| ApiError::NotFound(format!("Unknown remote server `{server}`")))?;
        if let Some(name) = name {
            remotes.insert(name.to_owned(), entry);
        }
        self.settings_replace_remotes(expected, remotes).await?;
        *self.inner.settings.remotes.lock().await = None;
        self.inner.remote_configs().await.map(|_| ())
    }
}

impl RouterInner {
    /// Loaded once; `~/.config/axome/client.pem` may be a provisioned secret
    /// linked into place, like `~/.ssh/id_ed25519`.
    pub(super) async fn client_identity(&self) -> Result<Arc<Identity>, ApiError> {
        self.identity
            .get_or_try_init(|| async {
                let dir = self.dirs.config.clone();
                tokio::task::spawn_blocking(move || {
                    Identity::load_or_generate(&dir, "client")
                        .map(Arc::new)
                        .map_err(|error| ApiError::Remote(format!("client identity: {error}")))
                })
                .await
                .map_err(|error| ApiError::Internal(error.to_string()))?
            })
            .await
            .map(Arc::clone)
    }

    pub(super) fn set_status(&self, server: &str, status: RemoteStatus) {
        self.slot(server).set_status(server, status, &self.events);
    }
    pub(super) fn slot(&self, server: &str) -> Arc<RemoteSlot> {
        Arc::clone(
            self.remotes
                .lock()
                .entry(server.to_owned())
                .or_insert_with(|| Arc::new(RemoteSlot::new())),
        )
    }

    pub(crate) async fn client(
        self: &Arc<Self>,
        server: &str,
    ) -> Result<Arc<RemoteClient>, ApiError> {
        let result = self.connect_client(server).await;
        if server != LOCAL {
            if let Err(error) = &result {
                self.set_status(server, RemoteStatus::error(error.to_string()));
            }
        }
        result
    }

    pub(super) async fn connect_client(
        self: &Arc<Self>,
        server: &str,
    ) -> Result<Arc<RemoteClient>, ApiError> {
        let config =
            if server == LOCAL {
                None
            } else {
                let remotes = self.remote_configs().await?;
                Some(remotes.get(server).cloned().ok_or_else(|| {
                    ApiError::NotFound(format!("Unknown remote server `{server}`"))
                })?)
            };
        self.configured_client(server, config).await
    }

    async fn configured_client(
        self: &Arc<Self>,
        server: &str,
        config: Option<RemoteSettings>,
    ) -> Result<Arc<RemoteClient>, ApiError> {
        let slot = self.slot(server);
        let mut cached = slot.cached.lock().await;
        if let Some(existing) = cached.as_ref() {
            if existing.config == config && !existing.client.is_closed() {
                return Ok(Arc::clone(&existing.client));
            }
        }
        if let Some(stale) = cached.take() {
            stale.client.close();
        }
        let client = Arc::new(if let Some(config) = &config {
            self.set_status(server, RemoteStatus::reconnecting(None));
            let fingerprint = Fingerprint::from_str(&config.fingerprint).map_err(|_| {
                ApiError::InvalidArgument(format!("Invalid fingerprint for remote `{server}`"))
            })?;
            let identity = self.client_identity().await?;
            RemoteClient::connect_host(&self.endpoint, &config.address, identity, fingerprint)
                .await
                .map_err(|error| remote_error(server, error))?
        } else {
            self.connect_local_service().await?
        });
        *cached = Some(CachedRemote {
            config,
            client: Arc::clone(&client),
        });
        if server != LOCAL {
            self.observe_client(server, &slot, &client);
        }
        self.ensure_events(server, &slot);
        Ok(client)
    }

    pub(super) fn observe_client(
        &self,
        server: &str,
        slot: &Arc<RemoteSlot>,
        client: &Arc<RemoteClient>,
    ) {
        self.set_status(server, RemoteStatus::connected());
        let observed = Arc::clone(client);
        let weak_slot = Arc::downgrade(slot);
        let events = Arc::clone(&self.events);
        let server = server.to_owned();
        tokio::spawn(async move {
            let reason = observed.closed().await.to_string();
            let Some(slot) = weak_slot.upgrade() else {
                return;
            };
            let cached = slot.cached.lock().await;
            if !cached
                .as_ref()
                .is_some_and(|cached| Arc::ptr_eq(&cached.client, &observed))
            {
                return;
            }
            slot.set_status(&server, RemoteStatus::error(reason), &events);
        });
    }

    async fn reload_settings(self: &Arc<Self>) {
        *self.settings.remotes.lock().await = None;
        if let Err(error) = self.remote_configs().await {
            tracing::warn!(%error, "local settings refresh failed");
        }
    }

    async fn remote_configs(self: &Arc<Self>) -> Result<Arc<RemoteConfigs>, ApiError> {
        let mut cache = self.settings.remotes.lock().await;
        if let Some(remotes) = &*cache {
            return Ok(Arc::clone(remotes));
        }
        // Connecting to LOCAL never depends on the settings it supplies.
        let settings = self
            .configured_client(LOCAL, None)
            .await?
            .settings_get_effective(None)
            .await
            .map_err(|error| remote_error(LOCAL, error))?
            .settings;
        *self.settings.window.lock() = settings.window;
        let remotes = Arc::new(settings.remotes);
        *cache = Some(Arc::clone(&remotes));
        drop(cache);

        let slots: Vec<_> = self
            .remotes
            .lock()
            .iter()
            .map(|(server, slot)| (server.clone(), Arc::clone(slot)))
            .collect();
        for (server, slot) in slots {
            if server == LOCAL {
                continue;
            }
            let expected = remotes.get(&server);
            if expected.is_none() {
                self.remotes.lock().remove(&server);
                slot.stop_events();
            }
            let mut cached = slot.cached.lock().await;
            if cached
                .as_ref()
                .is_some_and(|cached| cached.config.as_ref() != expected)
            {
                if let Some(stale) = cached.take() {
                    stale.client.close();
                    if expected.is_some() {
                        slot.set_status(&server, RemoteStatus::default(), &self.events);
                    }
                }
            }
        }
        Ok(remotes)
    }

    pub(crate) async fn evict(&self, server: &str, failed: &Arc<RemoteClient>) {
        let slot = self.remotes.lock().get(server).cloned();
        let Some(slot) = slot else {
            return;
        };
        let mut cached = slot.cached.lock().await;
        if cached
            .as_ref()
            .is_some_and(|cached| Arc::ptr_eq(&cached.client, failed))
        {
            if let Some(stale) = cached.take() {
                stale.client.close();
                if server == LOCAL {
                    self.set_local_status(LocalServiceStatus::Reconnecting);
                } else {
                    self.set_status(
                        server,
                        RemoteStatus::reconnecting(Some("Remote connection lost".into())),
                    );
                }
            }
        }
    }

    pub(super) fn remember_claim(
        self: &Arc<Self>,
        server: &str,
        folder: &str,
        watch: Option<(String, Vec<String>)>,
        git: bool,
    ) -> Arc<RemoteSlot> {
        let slot = self.slot(server);
        let mut claims = slot.claims.lock();
        let claim = claims.entry(folder.to_owned()).or_default();
        if let Some((owner, dirs)) = watch {
            claim.dirs_by_owner.insert(owner, dirs);
        }
        claim.git |= git;
        drop(claims);
        self.ensure_events(server, &slot);
        slot
    }

    pub(super) async fn sync_watch_dirs(
        self: &Arc<Self>,
        server: &str,
        slot: &RemoteSlot,
        project_path: String,
    ) -> Result<(), ApiError> {
        // Serialize updates with reconnect replay and final folder release. Always
        // send the latest union, not a snapshot from before acquiring the lock.
        let _restore = slot.claim_restore.lock().await;
        let Some(dirs) = slot
            .claims
            .lock()
            .get(&project_path)
            .map(FolderClaim::watch_dirs)
        else {
            return Ok(());
        };
        self.call_reply(server, Request::FilesWatchDirs { project_path, dirs })
            .await?
            .files_watch_dirs()
            .map_err(ApiError::from)
    }

    pub(super) fn ensure_events(self: &Arc<Self>, server: &str, slot: &Arc<RemoteSlot>) {
        let mut task = slot.events.lock();
        if task.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let router = Arc::downgrade(self);
        let slot = Arc::downgrade(slot);
        let server = server.to_owned();
        *task = Some(tokio::spawn(async move {
            run_events(router, slot, server).await;
        }));
    }
}

async fn run_events(router: Weak<RouterInner>, slot: Weak<RemoteSlot>, server: String) {
    let mut backoff = Backoff::default();
    loop {
        let (Some(router_now), Some(slot_now)) = (router.upgrade(), slot.upgrade()) else {
            return;
        };
        let client = match router_now.client(&server).await {
            Ok(client) => client,
            Err(ApiError::NotFound(_)) => return,
            Err(error) => {
                tracing::warn!(%server, %error, "remote events reconnect failed");
                drop(router_now);
                drop(slot_now);
                backoff.wait().await;
                continue;
            }
        };
        let Ok(events) = client.events().await else {
            router_now.evict(&server, &client).await;
            drop(router_now);
            drop(slot_now);
            backoff.wait().await;
            continue;
        };
        if server == LOCAL {
            // Global changes may have been missed while disconnected.
            router_now.reload_settings().await;
        }
        restore_claims(&server, &slot_now, &client).await;
        backoff.reset();
        // Cover changes made during subscription setup.
        let _ = (router_now.events)(tag(&server, HostEventWire::ExtensionsChanged(())));
        let _ = (router_now.events)(tag(&server, HostEventWire::ActiveWorkChanged(())));
        drop(router_now);
        drop(slot_now);

        tokio::pin!(events);
        loop {
            tokio::select! {
                frame = events.next() => match frame {
                    Some(Ok(EventFrame::Host { host: None, event })) => {
                        if server != LOCAL && matches!(event, HostEventWire::ProjectsChanged { .. }) {
                            continue;
                        }
                        let Some(router_now) = router.upgrade() else { return };
                        if server == LOCAL && matches!(&event, HostEventWire::SettingsChanged(change) if change.folder_path.is_none()) {
                            router_now.reload_settings().await;
                        }
                        if let Err(error) = (router_now.events)(tag(&server, event)) {
                            tracing::warn!(%server, %error, "remote host event delivery failed");
                        }
                    }
                    Some(Ok(_)) => continue,
                    None => break,
                    Some(Err(error)) => {
                        tracing::warn!(%server, %error, "remote events stream lost");
                        break;
                    }
                },
                _ = client.closed() => break,
            }
        }
        if let Some(router_now) = router.upgrade() {
            router_now.evict(&server, &client).await;
        } else {
            return;
        }
        backoff.wait().await;
    }
}

async fn restore_claims(server: &str, slot: &RemoteSlot, client: &RemoteClient) {
    let _restore = slot.claim_restore.lock().await;
    let claims: Vec<_> = slot
        .claims
        .lock()
        .iter()
        .map(|(folder, claim)| (folder.clone(), claim.clone()))
        .collect();
    for (folder, claim) in claims {
        let claim_result = client
            .call_as(
                None,
                &Request::FolderClaim {
                    folder_path: folder.clone(),
                },
                Reply::folder_claim,
            )
            .await;
        if let Err(error) = claim_result {
            tracing::warn!(%server, %folder, %error, "remote folder claim restoration failed");
            continue;
        }
        if !claim.dirs_by_owner.is_empty() {
            let dirs = claim.watch_dirs();
            let result = client
                .call_as(
                    None,
                    &Request::FilesWatchDirs {
                        project_path: folder.clone(),
                        dirs,
                    },
                    Reply::files_watch_dirs,
                )
                .await;
            if let Err(error) = result {
                tracing::warn!(%server, %folder, %error, "remote file watch restoration failed");
            }
        }
        if claim.git {
            let result = client
                .call_as(
                    None,
                    &Request::GitWatch {
                        project_path: folder.clone(),
                    },
                    Reply::git_watch,
                )
                .await;
            if let Err(error) = result {
                tracing::warn!(%server, %folder, %error, "remote git watch restoration failed");
            }
        }
    }
}

fn tag(server: &str, mut event: HostEventWire) -> DesktopEvent {
    if server != LOCAL {
        let qualify = |path: &mut String| *path = Target::remote_uri(server, path);
        match &mut event {
            HostEventWire::FilesChanged(event) => qualify(&mut event.folder_path),
            HostEventWire::GitChanged(event) => qualify(&mut event.folder_path),
            HostEventWire::SettingsChanged(event) => {
                if let Some(folder) = &mut event.folder_path {
                    qualify(folder);
                }
                tag_host_diagnostics(&mut event.diagnostics, server);
            }
            HostEventWire::FileMoved {
                folder_path,
                old_path,
                new_path,
                ..
            } => {
                qualify(folder_path);
                qualify(old_path);
                qualify(new_path);
            }
            HostEventWire::FileDeleted(path)
            | HostEventWire::TasksChanged(path)
            | HostEventWire::NixChanged(path)
            | HostEventWire::SessionsChanged(path)
            | HostEventWire::NotesChanged(path)
            | HostEventWire::ExtensionStopped {
                folder: Some(path), ..
            } => qualify(path),
            _ => {}
        }
    }
    DesktopEvent::Service {
        server: (server != LOCAL).then(|| server.to_owned()),
        event,
    }
}

/// Retag diagnostics resolved by `server`'s daemon: `Host` origin, and paths in
/// `axome://<server>/…` form so two same-named `settings.jsonc` files on
/// different machines stay distinguishable both to code and in the status bar.
pub(super) fn tag_host_diagnostics(diagnostics: &mut [SettingsDiagnostic], server: &str) {
    for diagnostic in diagnostics {
        diagnostic.origin = SettingsOrigin::Host;
        diagnostic.path = format!(
            "axome://{server}/{}",
            diagnostic.path.trim_start_matches('/')
        );
    }
}

/// Overlay the desktop's own `DESKTOP_SECTIONS` onto a remote workspace's
/// effective settings: host sections resolve on the machine that runs the
/// folder, window/typography/remotes describe this window.
///
/// Both machines' diagnostics survive the merge, the daemon's retagged as
/// `Host` so the desktop can tell them apart.
pub(super) fn merge_desktop_sections(
    remote: &mut EffectiveSettingsPayload,
    local: EffectiveSettingsPayload,
    server: &str,
) {
    remote.settings.window = local.settings.window;
    remote.settings.typography = local.settings.typography;
    remote.settings.remotes = local.settings.remotes;
    tag_host_diagnostics(&mut remote.diagnostics, server);
    remote.diagnostics.extend(local.diagnostics);
}

impl RemoteStatus {
    pub(super) fn connected() -> Self {
        Self {
            connected: true,
            last_error: None,
            state: "connected".into(),
        }
    }

    pub(super) fn reconnecting(last_error: Option<String>) -> Self {
        Self {
            connected: false,
            last_error,
            state: "reconnecting".into(),
        }
    }

    pub(super) fn error(error: String) -> Self {
        Self {
            connected: false,
            last_error: Some(error),
            state: "error".into(),
        }
    }
}

impl RemoteSlot {
    pub(super) fn set_status(
        &self,
        server: &str,
        status: RemoteStatus,
        events: &EventSink<DesktopEvent>,
    ) {
        let mut current = self.status.lock();
        if *current == status {
            return;
        }
        *current = status.clone();
        drop(current);
        let _ = events(DesktopEvent::RemoteStatus {
            server: server.into(),
            connected: status.connected,
            last_error: status.last_error,
            state: status.state,
        });
    }
}

pub(super) struct Backoff(Duration);

impl Default for Backoff {
    fn default() -> Self {
        Self(Duration::from_secs(1))
    }
}

impl Backoff {
    pub(super) async fn wait(&mut self) {
        sleep(self.0).await;
        self.0 = (self.0 * 2).min(Duration::from_secs(30));
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::settings::*;
    use std::collections::BTreeMap;

    #[test]
    fn settings_effective_merges_desktop_sections() {
        let mut remote = EffectiveSettingsPayload {
            settings: EffectiveSettings::default(),
            diagnostics: vec![diagnostic("/srv/repo/.axome/settings.jsonc", "/explorer")],
        };
        remote.settings.typography.code_font_size = 11;
        remote.settings.explorer.exclude = BTreeMap::from([("**/target".to_owned(), true)]);
        remote.settings.nix.eval_timeout_secs = 42;

        let mut local = EffectiveSettingsPayload {
            settings: EffectiveSettings::default(),
            diagnostics: vec![diagnostic(
                "/home/me/.config/axome/settings.jsonc",
                "/window",
            )],
        };
        local.settings.typography.code_font_size = 17;
        local.settings.window.show_subscriptions_applet = false;
        local.settings.remotes = BTreeMap::from([(
            "loop".to_owned(),
            RemoteSettings {
                address: "127.0.0.1:7420".to_owned(),
                fingerprint: "SHA256:beef".to_owned(),
            },
        )]);

        merge_desktop_sections(&mut remote, local, "loop");

        // Desktop sections win, host sections stay on the daemon's values.
        assert_eq!(remote.settings.typography.code_font_size, 17);
        assert!(!remote.settings.window.show_subscriptions_applet);
        assert!(remote.settings.remotes.contains_key("loop"));
        assert_eq!(
            remote.settings.explorer.exclude,
            BTreeMap::from([("**/target".to_owned(), true)])
        );
        assert_eq!(remote.settings.nix.eval_timeout_secs, 42);

        // Each merged diagnostic says which machine resolved it, keeps its
        // layer, and keeps a path that names the machine too.
        let merged: Vec<_> = remote
            .diagnostics
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic.origin,
                    diagnostic.layer,
                    diagnostic.path.as_str(),
                )
            })
            .collect();
        assert_eq!(
            merged,
            vec![
                (
                    SettingsOrigin::Host,
                    SettingsLayerKind::Folder,
                    "axome://loop/srv/repo/.axome/settings.jsonc"
                ),
                (
                    SettingsOrigin::Desktop,
                    SettingsLayerKind::Folder,
                    "/home/me/.config/axome/settings.jsonc"
                )
            ]
        );
    }

    fn diagnostic(path: &str, pointer: &str) -> SettingsDiagnostic {
        SettingsDiagnostic {
            layer: SettingsLayerKind::Folder,
            origin: SettingsOrigin::Desktop,
            path: path.to_owned(),
            pointer: pointer.to_owned(),
            code: SettingsDiagnosticCode::InvalidValue,
            severity: SettingsDiagnosticSeverity::Warning,
            message: "bad value".to_owned(),
        }
    }
}
