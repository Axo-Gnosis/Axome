use crate::{
    config::RunningConfig, events::HostEvents, folders::FolderRegistry, membership,
    network::NetworkSlot, route, runs::RunRegistry, session::Session,
};
use axome_client::MachineId;
use axome_core::{
    errors::ApiError, services::settings_resolution::resolve_effective_settings_for_folder_path,
    Host,
};
use axome_protocol::{
    rpc::{EventFrame, HostEventWire, WireError},
    settings::MachineSettings,
};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::sync::{Mutex, Semaphore};

/// Network and web connections share one budget; loopback has its own, so
/// strangers on the network listener cannot hold the slots the desktop and
/// CLI need.
const MAX_REMOTE_CONNECTIONS: usize = 128;
const MAX_LOCAL_CONNECTIONS: usize = 32;
const MAX_ACTIVE_REQUESTS: usize = 64;
/// Calls waiting on another machine hold no execution permit, so a frozen peer
/// cannot starve local work; this caps how many of them are in flight.
const MAX_FORWARDED_REQUESTS: usize = 32;

pub(crate) struct ServerContext {
    pub local_client: MachineId,
    pub config: RunningConfig,
    pub identity: Arc<axome_client::Identity>,
    pub network: NetworkSlot,
    pub config_edit: Mutex<()>,
    pub remote_connections: Arc<Semaphore>,
    pub local_connections: Arc<Semaphore>,
    pub request_permits: Arc<Semaphore>,
    pub forward_permits: Arc<Semaphore>,
    pub dirs: axome_core::HostDirs,
    pub routing_sessions: parking_lot::Mutex<Vec<std::sync::Weak<Mutex<Session>>>>,
    pub quit: Arc<tokio::sync::Notify>,
    /// Set before `quit` wakes shutdown, so loopback connections close with the quit code.
    pub quitting: AtomicBool,
    pub revoked: tokio::sync::broadcast::Sender<MachineId>,
    pub pairing: Mutex<()>,
    pub membership: Mutex<Option<membership::Worker>>,
    pub folders: Arc<FolderRegistry>,
    pub host_events: HostEvents,
    /// The machines last announced as `MachinesChanged`; see `global_settings_changed`.
    machines: parking_lot::Mutex<BTreeMap<String, MachineSettings>>,
    pub runs: RunRegistry,
    /// Per-connection LSP streams, keyed by session id. A session's stream
    /// owns its server: closing it kills the process.
    pub lsp: crate::lsp_stream::LspStreams,
}

impl ServerContext {
    pub(crate) fn machines_changed(&self) {
        let _ = self.host_events.send(Arc::new(EventFrame::Host {
            host: None,
            event: HostEventWire::MachinesChanged(()),
        }));
    }

    /// Announces the global settings change if it altered the machines. Explicit
    /// writes and filesystem notifications can report the same edit, and every
    /// announcement can start a coordinator sync, so only a real change counts.
    pub(crate) fn global_settings_changed(&self) {
        let machines = resolve_effective_settings_for_folder_path(&self.dirs, None)
            .settings
            .machines;
        let mut announced = self.machines.lock();
        if *announced != machines {
            *announced = machines;
            self.machines_changed();
        }
    }

    /// The budget an RPC to `destination` runs under: local execution or forwarding.
    pub(crate) fn permits_for(&self, destination: &route::Destination) -> &Arc<Semaphore> {
        match destination {
            route::Destination::Here => &self.request_permits,
            route::Destination::Machine(_) => &self.forward_permits,
        }
    }

    pub(crate) fn config_changed(&self) {
        let _ = self.host_events.send(Arc::new(EventFrame::Host {
            host: None,
            event: HostEventWire::ServiceConfigChanged(()),
        }));
    }

    pub(crate) fn request_quit(&self) {
        self.quitting.store(true, Ordering::Release);
        self.quit.notify_one();
    }

    #[cfg(test)]
    pub(crate) fn for_test(host: &Host, events: HostEvents) -> Self {
        let identity =
            axome_client::Identity::load_or_generate(&host.dirs.config, "server").unwrap();
        let local = axome_client::Identity::load_or_generate(&host.dirs.data, "local").unwrap();
        let config = RunningConfig::new(
            identity.id(),
            crate::config::default_path(&host.dirs.config),
            None,
            &Default::default(),
        );
        Self::new(local.id(), identity, host.dirs.clone(), config, events)
    }

    pub(crate) fn new(
        local_client: MachineId,
        identity: axome_client::Identity,
        dirs: axome_core::HostDirs,
        config: RunningConfig,
        host_events: HostEvents,
    ) -> Self {
        let machines = resolve_effective_settings_for_folder_path(&dirs, None)
            .settings
            .machines;
        Self {
            local_client,
            identity: Arc::new(identity),
            network: NetworkSlot::default(),
            config_edit: Mutex::new(()),
            remote_connections: Arc::new(Semaphore::new(MAX_REMOTE_CONNECTIONS)),
            local_connections: Arc::new(Semaphore::new(MAX_LOCAL_CONNECTIONS)),
            request_permits: Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS)),
            forward_permits: Arc::new(Semaphore::new(MAX_FORWARDED_REQUESTS)),
            dirs,
            routing_sessions: Default::default(),
            quit: Default::default(),
            quitting: AtomicBool::new(false),
            revoked: tokio::sync::broadcast::channel(128).0,
            config,
            pairing: Mutex::new(()),
            membership: Mutex::new(None),
            folders: Arc::new(FolderRegistry::default()),
            host_events,
            machines: parking_lot::Mutex::new(machines),
            lsp: crate::lsp_stream::LspStreams::new(),
            runs: RunRegistry::default(),
        }
    }
}

pub(crate) async fn on_host<T: Send + 'static>(
    host: &Arc<Host>,
    op: impl FnOnce(&Arc<Host>) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, WireError> {
    let admission = Arc::clone(&host.admission).read_owned().await;
    let host = Arc::clone(host);
    Ok(tokio::task::spawn_blocking(move || {
        let _admission = admission;
        op(&host)
    })
    .await
    .map_err(ApiError::from)??)
}
