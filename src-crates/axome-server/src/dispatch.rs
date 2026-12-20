use crate::{
    auth,
    config::RunningConfig,
    coordinator,
    events::HostEvents,
    folders::{require_absolute, FolderOperation, FolderRegistry},
    membership,
    network::NetworkSlot,
    pairing, route,
    runs::RunRegistry,
    session::{unauthorized, Session},
};
use axome_client::{parse_id, MachineId, RemoteClient, RemoteError};
use axome_core::{errors::ApiError, Host};
use axome_protocol::{
    git::{GitWorktreeCheckout, GitWorktreeList, GitWorktreeOp, GitWorktreeResult},
    machines::{Machine, MachineSource, Member, MemberList, Membership, PairedDevice},
    pairing::PairLink,
    pty::{PtyKind, TerminalAction},
    rpc::{
        EventFrame, HostEventWire, Reply, Request, Response, RunStatus, WireError,
        MAX_WHOLE_FILE_BYTES,
    },
    server_config::{RelayConfig, RelayProbe, ServerConfigView},
    settings::RemoteSettings,
};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{Mutex, Semaphore};

const MAX_CONNECTIONS: usize = 128;
const MAX_ACTIVE_REQUESTS: usize = 64;
const PAIR_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) struct ServerContext {
    pub authorized_keys_file: Option<PathBuf>,
    pub local_client: MachineId,
    pub config: RunningConfig,
    pub identity: Arc<axome_client::Identity>,
    pub network: NetworkSlot,
    pub config_edit: Mutex<()>,
    pub permits: Arc<Semaphore>,
    pub request_permits: Arc<Semaphore>,
    pub dirs: axome_core::HostDirs,
    pub routing_sessions: parking_lot::Mutex<Vec<std::sync::Weak<Mutex<Session>>>>,
    pub quit: Arc<tokio::sync::Notify>,
    pub revoked: tokio::sync::broadcast::Sender<MachineId>,
    pub pairing: Mutex<()>,
    pub membership: Mutex<Option<membership::Worker>>,
    pub folders: Arc<FolderRegistry>,
    pub host_events: HostEvents,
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

    pub(crate) fn config_changed(&self) {
        let _ = self.host_events.send(Arc::new(EventFrame::Host {
            host: None,
            event: HostEventWire::ServiceConfigChanged(()),
        }));
    }

    pub(crate) fn request_quit(&self) {
        let _ = self
            .host_events
            .send(Arc::new(EventFrame::ServiceStopping { quit: true }));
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
        Self::new(
            None,
            local.id(),
            identity,
            host.dirs.clone(),
            config,
            events,
        )
    }

    pub(crate) fn new(
        authorized_keys_file: Option<PathBuf>,
        local_client: MachineId,
        identity: axome_client::Identity,
        dirs: axome_core::HostDirs,
        config: RunningConfig,
        host_events: HostEvents,
    ) -> Self {
        Self {
            authorized_keys_file,
            local_client,
            identity: Arc::new(identity),
            network: NetworkSlot::default(),
            config_edit: Mutex::new(()),
            permits: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            request_permits: Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS)),
            dirs,
            routing_sessions: Default::default(),
            quit: Default::default(),
            revoked: tokio::sync::broadcast::channel(128).0,
            config,
            pairing: Mutex::new(()),
            membership: Mutex::new(None),
            folders: Arc::new(FolderRegistry::default()),
            host_events,
            lsp: crate::lsp_stream::LspStreams::new(),
            runs: RunRegistry::default(),
        }
    }
}

struct DispatchRuntime<'a> {
    host: &'a Arc<Host>,
    context: &'a Arc<ServerContext>,
    session: &'a Arc<Mutex<Session>>,
}

/// One daemon-side method per operation.
///
/// The route distinguishes workspace claims from admitted reads and host
/// selection. Handwritten exceptions handle browsing, explicit ownership,
/// process metadata, streams, and pairing.
macro_rules! dispatch_operation {
    (#[route(none)] ChatTransfer => $($rest:tt)*) => {};
    (#[route(none)] MachinesList => $($rest:tt)*) => {};
    (#[route(local)] MachinePair => $($rest:tt)*) => {};
    (#[route(local)] MachineRename => $($rest:tt)*) => {};
    (#[route(local)] MachineRemove => $($rest:tt)*) => {};
    (#[route(local)] DevicesList => $($rest:tt)*) => {};
    (#[route(local)] DeviceRemove => $($rest:tt)*) => {};
    (#[route(local)] ServiceQuit => $($rest:tt)*) => {};
    (#[route(document)] FileWrite => $($rest:tt)*) => {};
    (#[route(document)] $variant:ident => $method:ident(
        $project_path:ident: $project_type:ty, $file_path:ident: $file_type:ty
    ) -> $return_type:ty;) => {
        async fn $method(&self, $project_path: $project_type, $file_path: $file_type) -> Result<$return_type, WireError> {
            self.document_io($project_path, move |host, root| host.$method(root, $file_path)).await
        }
    };
    (#[route(folder_path)] ChatClose => $($rest:tt)*) => {};
    (#[route($route:ident)] FolderClaim => $($rest:tt)*) => {};
    (#[route($route:ident)] FolderRelease => $($rest:tt)*) => {};
    (#[route($route:ident)] FolderResolve => $($rest:tt)*) => {};
    (#[route($route:ident)] FolderPathRoot => $($rest:tt)*) => {};
    (#[route($route:ident)] AppRuntimeInfo => $($rest:tt)*) => {};
    (#[route($route:ident)] FolderListEntries => $($rest:tt)*) => {};
    (#[route($route:ident)] FilesWatchDirs => $($rest:tt)*) => {};
    (#[route($route:ident)] GitWatch => $($rest:tt)*) => {};
    (#[route($route:ident)] GitGetBrief => $($rest:tt)*) => {};
    (#[route($route:ident)] GitWorktreeList => $($rest:tt)*) => {};
    (#[route($route:ident)] GitWorktreeDefaultPath => $($rest:tt)*) => {};
    (#[route($route:ident)] GitWorktree => $($rest:tt)*) => {};
    (#[route($route:ident)] ShellStart => $($rest:tt)*) => {};
    (#[route($route:ident)] TasksStart => $($rest:tt)*) => {};
    (#[route(folder_read)] TerminalAction => $($rest:tt)*) => {};
    (#[route($route:ident)] LspStart => $($rest:tt)*) => {};
    (#[route(local)] ServerConfigGet => $($rest:tt)*) => {};
    (#[route(local)] ServerConfigSetNetwork => $($rest:tt)*) => {};
    (#[route(local)] ServerConfigSetRelay => $($rest:tt)*) => {};
    (#[route(local)] ServerConfigRemoveRelay => $($rest:tt)*) => {};
    (#[route(local)] ServerConfigProbeRelay => $($rest:tt)*) => {};
    (#[route(local)] PairingCreate => $($rest:tt)*) => {};
    (#[route(local)] MembershipGet => $($rest:tt)*) => {};
    (#[route(local)] MembershipLeave => $($rest:tt)*) => {};
    (#[route(local)] MembersList => $($rest:tt)*) => {};
    (#[route(local)] MemberRemove => $($rest:tt)*) => {};
    (#[route(local)] ServerConfigSetCoordinator => $($rest:tt)*) => {};
    (#[route(connection)] $($rest:tt)*) => {};
    (#[route(run)] $($rest:tt)*) => {};
    (
        #[route(server)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        /// Host-global operations run on the daemon, without claiming a folder.
        async fn $method(&self, $($argument: $argument_type),*) -> Result<$return_type, WireError> {
            self.on_host(move |host| host.$method($($argument),*)).await
        }
    };
    // Session-keyed ops answer only to the connection holding that session's
    // stream lease, which the generated shape cannot check.
    (#[route(lsp)] $($rest:tt)*) => {};
    (
        #[route(opt_folder_path)]
        $variant:ident => $method:ident(
            $folder_path:ident: $folder_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $folder_path: $folder_path_type) -> Result<$return_type, WireError> {
            let folder = match $folder_path.as_deref() {
                Some(folder) => Some(self.claim(folder, "folder_path").await?),
                None => None,
            };
            match folder {
                Some(folder) => self.on_host_admitted(folder, move |host| host.$method($folder_path)).await,
                None => self.on_host(move |host| host.$method($folder_path)).await,
            }
        }
    };
    (
        #[route(none)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $($argument: $argument_type),*) -> Result<$return_type, WireError> {
            self.on_host(move |host| host.$method($($argument),*)).await
        }
    };
    (
        #[route(folder_read)]
        $variant:ident => $method:ident(
            $folder_path:ident: $folder_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $folder_path: $folder_path_type) -> Result<$return_type, WireError> {
            require_absolute(&$folder_path, stringify!($folder_path))?;
            self.on_host(move |host| host.$method($folder_path)).await
        }
    };
    (
        #[route(local)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $($argument: $argument_type),*) -> Result<$return_type, WireError> {
            self.on_local(move |host, _| host.$method($($argument),*)).await
        }
    };
    (
        #[route($route:ident)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $($argument: $argument_type),*) -> Result<$return_type, WireError> {
            let folder = self.claim(&$route, stringify!($route)).await?;
            self.on_host_admitted(folder, move |host| host.$method($($argument),*)).await
        }
    };
}

macro_rules! define_dispatch {
    (
        $(
            #[route($route:ident)]
            $variant:ident => $method:ident(
                $($argument:ident: $argument_type:ty),* $(,)?
            ) -> $return_type:ty;
        )*
    ) => {
        impl DispatchRuntime<'_> {
            async fn dispatch(&self, request: Request) -> Response {
                match request {
                    $(
                        Request::$variant { $($argument),* } => self
                            .$method($($argument),*)
                            .await
                            .map(Reply::$variant),
                    )*
                }
            }

            $(
                dispatch_operation! {
                    #[route($route)]
                    $variant => $method(
                        $($argument: $argument_type),*
                    ) -> $return_type;
                }
            )*
        }
    };
}

axome_protocol::axome_rpc_ops!(define_dispatch);

pub(crate) async fn handle(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    session: &Arc<Mutex<Session>>,
    request: Request,
) -> Response {
    if !matches!(&request, Request::Pair { .. }) {
        session.lock().await.require_paired()?;
    }
    DispatchRuntime {
        host,
        context,
        session,
    }
    .dispatch(request)
    .await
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

fn validate_machine_name(name: &str) -> Result<(), ApiError> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ApiError::InvalidArgument(
            "Machine name must match [A-Za-z0-9_-]+".into(),
        ));
    }
    Ok(())
}

impl DispatchRuntime<'_> {
    async fn require_local(&self) -> Result<(), WireError> {
        if !self.session.lock().await.local {
            return Err(unauthorized("only available to clients on this computer"));
        }
        Ok(())
    }

    async fn on_local<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Host, &RunningConfig) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, WireError> {
        self.require_local().await?;
        let context = Arc::clone(self.context);
        self.on_host(move |host| op(host, &context.config)).await
    }

    async fn remotes(&self) -> Result<BTreeMap<String, RemoteSettings>, WireError> {
        self.on_host(|host| Ok(host.settings_get_effective(None)?.settings.remotes))
            .await
    }

    async fn machines_list(&self) -> Result<Vec<Machine>, WireError> {
        self.on_host(|host| {
            let mut machines = Vec::new();
            for (name, remote) in host.settings_get_effective(None)?.settings.remotes {
                if let Err(error) = parse_id(&remote.id) {
                    tracing::warn!(%name, %error, "skipping invalid remote");
                    continue;
                }
                machines.push(Machine {
                    id: remote.id,
                    name,
                    addresses: remote.addresses,
                    source: MachineSource::Direct,
                });
            }
            for machine in membership::machines(&host.dirs.data)? {
                if !machines.iter().any(|direct| direct.id == machine.id) {
                    machines.push(Machine {
                        id: machine.id,
                        name: machine.name,
                        addresses: machine.addresses,
                        source: MachineSource::Coordinator,
                    });
                }
            }
            Ok(machines)
        })
        .await
    }

    async fn machine_pair(
        &self,
        link: String,
        name: String,
        replace: bool,
    ) -> Result<Machine, WireError> {
        self.require_local().await?;
        validate_machine_name(&name)?;
        let link = link
            .parse::<PairLink>()
            .map_err(ApiError::InvalidArgument)?;
        let key = parse_id(&link.id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        let _edit = if link.join {
            Some(self.context.config_edit.lock().await)
        } else {
            None
        };
        let joining = if link.join {
            let guard = self.context.membership.lock().await;
            if self.context.config.coordinator() {
                return Err(ApiError::InvalidArgument(
                    "A coordinator cannot join another list.".into(),
                )
                .into());
            }
            if let Some(managed) = self.membership_get().await? {
                return Err(ApiError::InvalidArgument(format!(
                    "Already managed by {}. Leave it first.",
                    managed.coordinator_name
                ))
                .into());
            }
            Some(guard)
        } else {
            None
        };
        let expected = self.remotes().await?;
        if expected.contains_key(&name) != replace {
            return Err(ApiError::InvalidArgument(if replace {
                format!("Machine `{name}` no longer exists; use Pair instead")
            } else {
                format!("Machine `{name}` already exists; use Re-pair instead")
            })
            .into());
        }
        let unavailable = |error: RemoteError| WireError::HostUnavailable {
            host: link.id.clone(),
            message: error.to_string(),
        };
        let network = self
            .context
            .network
            .get(self.context)
            .await
            .map_err(unavailable)?;
        if link.join {
            let relays = self
                .context
                .config
                .effective(link.relays.clone())
                .map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
            network
                .set_relays(&relays)
                .await
                .map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        }
        let result: Result<_, WireError> = async {
            let client = self.pair_with_machine(&network, &link, key, &name).await?;
            let mut remotes = expected.clone();
            let old = remotes.insert(
                name.clone(),
                RemoteSettings {
                    addresses: link.addresses.clone(),
                    id: link.id.clone(),
                },
            );
            let unchanged = expected == remotes;
            self.on_host(move |host| host.settings_replace_remotes(expected, remotes))
                .await?;
            if let Some(mut slot) = joining {
                membership::join(self.context, &mut slot, key, client, link.relays.clone()).await?;
            } else {
                client.close();
                // Re-pairing can restore access without changing the watched settings.
                if unchanged {
                    self.context.machines_changed();
                }
            }
            Ok(old)
        }
        .await;
        if link.join && result.is_err() {
            // An unsuccessful invitation must not leave its relay pins installed.
            self.context
                .network
                .refresh_relays(self.context)
                .await
                .map_err(unavailable)?;
        }
        if let Some(previous) = result?.filter(|previous| previous.id != link.id) {
            route::close_machine(self.context, &previous.id).await;
        }
        Ok(Machine {
            id: link.id,
            name,
            addresses: link.addresses,
            source: MachineSource::Direct,
        })
    }

    async fn pair_with_machine(
        &self,
        network: &axome_client::transport::Network,
        link: &PairLink,
        key: MachineId,
        name: &str,
    ) -> Result<RemoteClient, WireError> {
        let addr = network.address_of(key, &link.addresses).await;
        if addr.addrs.is_empty() {
            return Err(WireError::InvalidArgument {
                message: "This link has no address this computer can reach. Add a relay both machines use, or pair on the same network.".into(),
            });
        }
        let direct_only = addr.relay_urls().next().is_none();
        let client = RemoteClient::connect(network.endpoint(), addr)
            .await
            .map_err(|error| WireError::HostUnavailable {
                host: link.id.clone(),
                message: if direct_only {
                    format!("{error} (no shared relay)")
                } else {
                    error.to_string()
                },
            })?;
        let label = if link.join {
            crate::config::machine_name()
        } else {
            name.to_owned()
        };
        // The other machine answers at once; a stuck one must not hold this RPC.
        tokio::time::timeout(PAIR_TIMEOUT, client.pair(&link.token, &label, link.join))
            .await
            .unwrap_or_else(|_| {
                Err(RemoteError::Timeout(format!(
                    "The other machine did not answer the pairing request within {} seconds",
                    PAIR_TIMEOUT.as_secs()
                )))
            })
            .map_err(|error| match error {
                RemoteError::Wire(WireError::Unauthorized { message }) => {
                    WireError::InvalidArgument { message }
                }
                other => WireError::HostUnavailable {
                    host: link.id.clone(),
                    message: other.to_string(),
                },
            })?;
        Ok(client)
    }

    async fn machine_rename(&self, id: String, name: String) -> Result<(), WireError> {
        self.change_machine(&id, Some(name)).await
    }

    async fn machine_remove(&self, id: String) -> Result<(), WireError> {
        self.change_machine(&id, None).await?;
        route::close_machine(self.context, &id).await;
        Ok(())
    }

    async fn change_machine(&self, id: &str, name: Option<String>) -> Result<(), WireError> {
        self.require_local().await?;
        parse_id(id).map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
        let expected = self.remotes().await?;
        let (current, entry) = expected
            .iter()
            .find(|(_, entry)| entry.id == id)
            .ok_or_else(|| ApiError::NotFound(format!("Unknown machine {id}")))?;
        let mut remotes = expected.clone();
        remotes.remove(current);
        if let Some(name) = name {
            validate_machine_name(&name)?;
            if expected.contains_key(&name) {
                return Err(ApiError::InvalidArgument("Machine name already exists".into()).into());
            }
            remotes.insert(name, entry.clone());
        }
        self.on_host(move |host| host.settings_replace_remotes(expected, remotes))
            .await
    }

    async fn membership_get(&self) -> Result<Option<Membership>, WireError> {
        self.on_local(|host, _| {
            Ok(membership::get(
                &host.dirs.data,
                &host.settings_get_effective(None)?.settings.remotes,
            )?)
        })
        .await
    }

    async fn membership_leave(&self) -> Result<(), WireError> {
        self.require_local().await?;
        Ok(membership::leave(self.context).await?)
    }

    async fn members_list(&self) -> Result<Vec<Member>, WireError> {
        self.on_local(|host, _| Ok(coordinator::list(&host.dirs.data)?))
            .await
    }

    async fn member_remove(&self, id: String) -> Result<(), WireError> {
        self.require_local().await?;
        let key = parse_id(&id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        self.remove_peer(key, true).await
    }

    async fn machines_leave(&self) -> Result<(), WireError> {
        let key = self.member_peer().await?;
        let _pairing = self.context.pairing.lock().await;
        if !self
            .on_host(move |host| Ok(coordinator::remove(&host.dirs.data, &key.to_string())?))
            .await?
        {
            return Err(unauthorized("not a member"));
        }
        // Voluntary leave keeps the direct pairing.
        self.context.machines_changed();
        Ok(())
    }

    async fn member_peer(&self) -> Result<MachineId, WireError> {
        match (
            self.context.config.coordinator(),
            self.session.lock().await.id,
        ) {
            (true, Some(key)) => Ok(key),
            _ => Err(unauthorized("not a member")),
        }
    }

    async fn machines_sync(&self, addresses: Option<Vec<String>>) -> Result<MemberList, WireError> {
        let key = self.member_peer().await?;
        let _pairing = self.context.pairing.lock().await;
        coordinator::sync(self.context, key, addresses).await
    }

    async fn devices_list(&self) -> Result<Vec<PairedDevice>, WireError> {
        let extra = self.context.authorized_keys_file.clone();
        self.on_local(move |host, _| Ok(auth::list(&host.dirs.config, extra.as_deref())))
            .await
    }

    async fn device_remove(&self, id: String) -> Result<(), WireError> {
        self.require_local().await?;
        let key = parse_id(&id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        self.remove_peer(key, false).await
    }

    async fn remove_peer(&self, key: MachineId, member: bool) -> Result<(), WireError> {
        let extra = self.context.authorized_keys_file.clone();
        let _pairing = self.context.pairing.lock().await;
        self.on_host(move |host| {
            if extra.is_some_and(|path| auth::file_contains_id(&path, key)) {
                return Err(ApiError::InvalidArgument(
                    "declared in configuration".into(),
                ));
            }
            if member
                && !coordinator::list(&host.dirs.data)?
                    .iter()
                    .any(|m| m.id == key.to_string())
            {
                return Err(ApiError::NotFound(format!(
                    "Unknown member {}",
                    key.to_string()
                )));
            }
            if !auth::remove(&host.dirs.config, key)? && !member {
                return Err(ApiError::NotFound(format!("Unknown device {key}")));
            }
            coordinator::remove(&host.dirs.data, &key.to_string())?;
            Ok(())
        })
        .await?;
        let _ = self.context.revoked.send(key);
        self.context.machines_changed();
        Ok(())
    }

    async fn service_quit(&self) -> Result<(), WireError> {
        self.require_local().await?;
        self.context.request_quit();
        Ok(())
    }

    async fn server_config_get(&self) -> Result<ServerConfigView, WireError> {
        self.require_local().await?;
        let _edit = self.context.config_edit.lock().await;
        self.config_view().await
    }

    async fn config_view(&self) -> Result<ServerConfigView, WireError> {
        Ok(self.context.config.view(self.context).await?)
    }

    async fn server_config_set_network(
        &self,
        enabled: bool,
    ) -> Result<ServerConfigView, WireError> {
        self.require_local().await?;
        let _edit = self.context.config_edit.lock().await;
        self.apply_network(enabled).await?;
        self.config_view().await
    }

    async fn apply_network(&self, enabled: bool) -> Result<(), WireError> {
        let config = &self.context.config;
        if config.listen.is_some() {
            return Err(
                ApiError::InvalidArgument("Network access is set by --listen".into()).into(),
            );
        }
        if !enabled && config.coordinator() {
            return Err(ApiError::InvalidArgument("Turn off the coordinator first".into()).into());
        }
        let previous = self
            .on_local(move |_, config| {
                let previous = crate::config::load(&config.path)?;
                config.write_network(enabled)?;
                Ok(previous)
            })
            .await?;
        let listen = previous.listen;
        if config.network() != enabled {
            match self
                .context
                .network
                .apply(self.host, self.context, enabled.then_some(listen))
                .await
            {
                Ok(bound) => config.update_network(listen, bound),
                Err(error) => {
                    config.write_network(previous.network)?;
                    return Err(ApiError::InvalidArgument(format!(
                        "Cannot listen on {listen}: {error}"
                    ))
                    .into());
                }
            }
        }
        self.context.config_changed();
        Ok(())
    }

    async fn server_config_set_coordinator(
        &self,
        enabled: bool,
    ) -> Result<ServerConfigView, WireError> {
        self.require_local().await?;
        let _edit = self.context.config_edit.lock().await;
        let _joining = self.context.membership.lock().await;
        if enabled && self.membership_get().await?.is_some() {
            return Err(
                ApiError::InvalidArgument("Leave the managed machine list first.".into()).into(),
            );
        }
        if enabled && !self.context.config.network() {
            self.apply_network(true).await?;
        }
        self.on_local(move |_, config| config.write_coordinator(enabled))
            .await?;
        self.context.config_changed();
        self.context.machines_changed();
        self.config_view().await
    }

    async fn server_config_set_relay(
        &self,
        relay: RelayConfig,
    ) -> Result<ServerConfigView, WireError> {
        self.edit_relays(move |config| config.set_relay(relay))
            .await
    }

    async fn server_config_remove_relay(&self, url: String) -> Result<ServerConfigView, WireError> {
        self.edit_relays(move |config| config.remove_relay(url))
            .await
    }

    async fn edit_relays(
        &self,
        edit: impl FnOnce(&RunningConfig) -> Result<(), ApiError> + Send + 'static,
    ) -> Result<ServerConfigView, WireError> {
        self.require_local().await?;
        let _edit = self.context.config_edit.lock().await;
        self.on_local(move |_, config| edit(config)).await?;
        self.context
            .network
            .refresh_relays(self.context)
            .await
            .map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        self.context.config_changed();
        if self.context.config.coordinator() {
            self.context.machines_changed();
        }
        self.config_view().await
    }

    async fn server_config_probe_relay(&self, url: String) -> Result<RelayProbe, WireError> {
        self.require_local().await?;
        Ok(axome_client::transport::probe_relay(&url)
            .await
            .map_err(|e| ApiError::InvalidArgument(e.to_string()))?)
    }

    async fn pairing_create(&self, host: Option<String>, join: bool) -> Result<String, WireError> {
        self.require_local().await?;
        let _edit = self.context.config_edit.lock().await;
        let _pairing = self.context.pairing.lock().await;
        let key = self.context.identity.id();
        let config = &self.context.config;
        let Some(bound) = config.bound().filter(|_| config.network()) else {
            return Err(ApiError::InvalidArgument(
                r#"Turn on "Allow other machines to connect" first"#.into(),
            )
            .into());
        };
        let host = host.map(|host| format!("{host}:{}", bound.port()));
        if host
            .as_deref()
            .is_some_and(|a| !axome_protocol::pairing::valid_address(a))
        {
            return Err(ApiError::InvalidArgument("Invalid pairing host".into()).into());
        }
        let network = self
            .context
            .network
            .current()
            .await
            .ok_or_else(|| ApiError::InvalidArgument("Network not running".into()))?;
        let addresses = config.addresses(&network, host);
        self.on_local(move |engine, config| {
            let relays = if join {
                config.own_relays()?
            } else {
                Vec::new()
            };
            pairing::issue(
                &engine.dirs.config,
                key,
                addresses,
                relays,
                config.coordinator(),
                join,
            )
            .map(|pairing| pairing.link)
            .map_err(|error| error.downcast::<ApiError>().unwrap_or_else(ApiError::from))
        })
        .await
    }

    async fn chat_transfer(
        &self,
        source_host: Option<String>,
        folder_path: String,
        session_id: String,
        target_host: Option<String>,
        target_folder: String,
    ) -> Result<axome_protocol::session::ChatCopied, WireError> {
        crate::chat_transfer::run(
            self.context,
            self.host,
            self.session,
            source_host,
            folder_path,
            session_id,
            target_host,
            target_folder,
        )
        .await
    }

    async fn on_host<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Arc<Host>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, WireError> {
        on_host(self.host, op).await
    }

    async fn on_host_admitted<T: Send + 'static>(
        &self,
        folder: FolderOperation,
        op: impl FnOnce(&Arc<Host>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, WireError> {
        let host = Arc::clone(self.host);
        Ok(tokio::task::spawn_blocking(move || {
            let _folder = folder;
            op(&host)
        })
        .await
        .map_err(ApiError::from)??)
    }

    async fn claim(&self, path: &str, field: &str) -> Result<FolderOperation, WireError> {
        self.context
            .folders
            .claim(self.host, self.session, path, field)
            .await
    }

    async fn chat_close(&self, folder_path: String, session_id: String) -> Result<(), WireError> {
        let folder = self.claim(&folder_path, "folder_path").await;
        let close = move |host: &Arc<Host>| host.chat_close(folder_path, session_id);
        match folder {
            Ok(folder) => self.on_host_admitted(folder, close).await,
            // The host still owns the session after its worktree is removed.
            Err(WireError::NotFound { .. }) => self.on_host(close).await,
            Err(error) => Err(error),
        }
    }

    async fn folder_claim(&self, folder_path: String) -> Result<(), WireError> {
        self.claim(&folder_path, "folder_path").await.map(drop)
    }

    async fn folder_release(&self, folder_path: String) -> Result<(), WireError> {
        self.context
            .folders
            .release(self.host, self.session, &folder_path)
            .await
    }

    async fn folder_path_root(
        &self,
        path: String,
    ) -> Result<axome_protocol::folder::PathRoot, WireError> {
        require_absolute(&path, "path")?;
        self.on_host(move |host| host.folder_path_root(path)).await
    }

    /// Resolving a browser/picker candidate is not an opened-folder claim.
    async fn folder_resolve(
        &self,
        path: String,
    ) -> Result<axome_protocol::folder::FolderInfo, WireError> {
        require_absolute(&path, "path")?;
        self.on_host(move |host| host.folder_resolve(path)).await
    }

    async fn app_runtime_info(&self) -> Result<axome_protocol::app::AppRuntimeInfo, WireError> {
        self.on_host(move |host| {
            host.app_runtime_info(
                env!("CARGO_PKG_NAME").into(),
                env!("CARGO_PKG_VERSION").into(),
            )
        })
        .await
    }

    /// Document I/O needs admission against destructive worktree changes, not a
    /// settings watcher or lasting project ownership on this connection.
    async fn document_io<T: Send + 'static>(
        &self,
        project_path: String,
        op: impl FnOnce(&Host, String) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, WireError> {
        require_absolute(&project_path, "project_path")?;
        self.on_host(move |host| {
            axome_core::services::folders::resolve_folder(&project_path)?;
            op(host, project_path)
        })
        .await
    }

    /// Writes mirror the read ceiling: a file too large to read back is not
    /// one the daemon will store either.
    async fn file_write(
        &self,
        project_path: String,
        file_path: String,
        content: String,
        expected_version: Option<String>,
    ) -> Result<String, WireError> {
        if content.len() > MAX_WHOLE_FILE_BYTES {
            return Err(WireError::InvalidArgument {
                message: format!(
                    "File {file_path} exceeds the {MAX_WHOLE_FILE_BYTES}-byte write limit"
                ),
            });
        }
        self.document_io(project_path, move |host, root| {
            host.file_write(root, file_path, content, expected_version)
        })
        .await
    }

    /// Browsing is not ownership: the browser walks directories the
    /// desktop never opens, so this claims nothing.
    async fn folder_list_entries(
        &self,
        path: String,
        show_hidden: bool,
    ) -> Result<Vec<axome_protocol::folder::FolderEntry>, WireError> {
        require_absolute(&path, "path")?;
        self.on_host(move |host| host.folder_list_entries(path, show_hidden))
            .await
    }

    async fn files_watch_dirs(
        &self,
        project_path: String,
        dirs: Vec<String>,
    ) -> Result<(), WireError> {
        let folder = self.claim(&project_path, "project_path").await?;
        let subscriber = self.session.lock().await.subscriber_id.clone();
        self.on_host_admitted(folder, move |host| {
            host.files_watch_dirs(subscriber, project_path, dirs)
        })
        .await
    }

    async fn git_watch(&self, project_path: String) -> Result<(), WireError> {
        let folder = self.claim(&project_path, "project_path").await?;
        // The shared folder guard fences publication against release.
        self.on_host_admitted(folder, move |host| host.git_watch(project_path, |_| true))
            .await
    }

    /// Home probes recent/discovered repositories without opening their tabs.
    async fn git_get_brief(
        &self,
        path: String,
    ) -> Result<axome_protocol::git::GitBrief, WireError> {
        require_absolute(&path, "path")?;
        self.on_host(move |host| host.git_get_brief(path)).await
    }

    async fn git_worktree_list(&self, path: String) -> Result<GitWorktreeList, WireError> {
        require_absolute(&path, "path")?;
        self.on_host(move |host| host.git_worktree_list(&path))
            .await
    }

    async fn git_worktree_default_path(
        &self,
        path: String,
        checkout: GitWorktreeCheckout,
        root: Option<String>,
    ) -> Result<String, WireError> {
        require_absolute(&path, "path")?;
        if let Some(root) = root.as_deref() {
            require_absolute(root, "root")?;
        }
        self.on_host(move |host| host.git_worktree_default_path(&path, checkout, root))
            .await
    }

    async fn git_worktree(
        &self,
        path: String,
        op: GitWorktreeOp,
    ) -> Result<GitWorktreeResult, WireError> {
        require_absolute(&path, "path")?;
        if !matches!(
            &op,
            GitWorktreeOp::Remove { .. } | GitWorktreeOp::Migrate { .. }
        ) {
            let folder = self.claim(&path, "path").await?;
            return self
                .on_host_admitted(folder, move |host| host.git_worktree(&path, op))
                .await;
        }
        // Authorization/controller admission already happened at the transport.
        // Never reclaim a folder the caller just released, or enter a shared
        // helper while holding the fair lock's exclusive permit.
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let admission = Arc::clone(&host.admission).write_owned().await;
            tokio::task::spawn_blocking(move || {
                let _admission = admission;
                let roots = host.git_worktree_affected_roots(&path, &op)?;
                context.folders.require_unowned_roots(&roots)?;
                let (removed, outcome) = host.drain_worktree_roots(&roots);
                for run_id in removed {
                    context.runs.invalidate(&run_id);
                }
                outcome?;
                host.git_worktree(&path, op).map_err(WireError::from)
            })
            .await
            .map_err(ApiError::from)?
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn start_run(
        &self,
        run_id: String,
        folder_path: String,
        start: impl FnOnce(&Host, String, String) -> Result<(), ApiError> + Send + 'static,
    ) -> Result<(), WireError> {
        let folder = self.claim(&folder_path, "folder_path").await?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        // Keep Host start and fanout publication together if the reply is canceled.
        tokio::spawn(async move {
            let _folder = folder;
            let _operation = context.runs.operation(&run_id).await;
            let id = run_id.clone();
            let server = Arc::clone(&context);
            tokio::task::spawn_blocking(move || {
                start(&host, id.clone(), folder_path)?;
                server.runs.publish_if_retained(&host, &id);
                Ok(())
            })
            .await
            .map_err(ApiError::from)?
        })
        .await
        .map_err(ApiError::from)?
    }

    /// Close retires the run's stream fanout; Stop leaves attached streams to see the exit.
    async fn terminal_action(
        &self,
        folder_path: String,
        run_id: String,
        terminal: PtyKind,
        action: TerminalAction,
    ) -> Result<(), WireError> {
        require_absolute(&folder_path, "folder_path")?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        // Finish the mutation and any fanout invalidation even if the reply is canceled.
        tokio::spawn(async move {
            let _admission = Arc::clone(&host.admission).read_owned().await;
            let _operation = context.runs.operation(&run_id).await;
            let id = run_id.clone();
            let server = Arc::clone(&context);
            tokio::task::spawn_blocking(move || {
                host.terminal_action(folder_path, id.clone(), terminal, action)?;
                if action == TerminalAction::Close {
                    server.runs.invalidate(&id);
                }
                Ok(())
            })
            .await
            .map_err(ApiError::from)?
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn shell_start(
        &self,
        run_id: String,
        folder_path: String,
        preset: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<(), WireError> {
        self.start_run(run_id, folder_path, move |host, id, folder| {
            host.shell_start(id, folder, preset, cols, rows)
        })
        .await
    }

    async fn tasks_start(
        &self,
        run_id: String,
        folder_path: String,
        task_id: String,
        active_file_path: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<(), WireError> {
        self.start_run(run_id, folder_path, move |host, id, folder| {
            host.tasks_start(id, folder, task_id, active_file_path, cols, rows)
        })
        .await
    }

    async fn run_status(&self, run_id: String) -> Result<RunStatus, WireError> {
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let _admission = Arc::clone(&host.admission).read_owned().await;
            let _operation = context.runs.operation(&run_id).await;
            tokio::task::spawn_blocking(move || host.run_status(&run_id))
                .await
                .map_err(ApiError::from)?
                .map_err(WireError::from)
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn lsp_start(
        &self,
        session_id: String,
        folder_path: String,
        server_definition_id: String,
        root_path: String,
    ) -> Result<(), WireError> {
        let folder = self.claim(&folder_path, "folder_path").await?;
        require_absolute(&root_path, "root_path")?;
        // The session's stream owns the server's lifetime, so a start without
        // one would spawn a process nobody can reach or kill, and only the
        // connection holding that stream may start it.
        let owner = self.session.lock().await.subscriber_id.clone();
        let lease = self.context.lsp.sink(&session_id, &owner).ok_or_else(|| {
            WireError::InvalidArgument {
                message: format!("no LSP stream is open for session {session_id}"),
            }
        })?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let _folder = folder;
            let _operation = Arc::clone(&lease.gate).lock_owned().await;
            if !context.lsp.is_current(&session_id, lease.token) {
                return Err(WireError::InvalidArgument {
                    message: "LSP stream closed before its server started".to_owned(),
                });
            }
            let id = session_id.clone();
            let start_host = Arc::clone(&host);
            tokio::task::spawn_blocking(move || {
                start_host.lsp_start(
                    id,
                    folder_path,
                    server_definition_id,
                    root_path,
                    lease.events,
                )
            })
            .await
            .map_err(ApiError::from)??;
            // Admission covers publication and this orphan cleanup even when
            // the RPC response was canceled while the child was spawning.
            if !context.lsp.is_current(&session_id, lease.token) {
                tokio::task::spawn_blocking(move || host.lsp_stop(session_id))
                    .await
                    .map_err(ApiError::from)??;
                return Err(WireError::InvalidArgument {
                    message: "LSP stream closed before its server started".to_owned(),
                });
            }
            Ok(())
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn lsp_stop(&self, session_id: String) -> Result<(), WireError> {
        // The connection holding the session's stream lease is the only one
        // allowed to stop it; otherwise one desktop could kill another's server.
        let owner = self.session.lock().await.subscriber_id.clone();
        let lease = self.context.lsp.sink(&session_id, &owner).ok_or_else(|| {
            WireError::InvalidArgument {
                message: format!("no LSP stream is open for session {session_id}"),
            }
        })?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let _admission = Arc::clone(&host.admission).read_owned().await;
            let _operation = Arc::clone(&lease.gate).lock_owned().await;
            if !context.lsp.is_current(&session_id, lease.token) {
                return Err(WireError::InvalidArgument {
                    message: format!("no LSP stream is open for session {session_id}"),
                });
            }
            tokio::task::spawn_blocking(move || host.lsp_stop(session_id))
                .await
                .map_err(ApiError::from)??;
            Ok(())
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn pair(&self, token: String, name: String, join: bool) -> Result<(), WireError> {
        let session = self.session.lock().await;
        let id = session.id.ok_or_else(|| WireError::InvalidArgument {
            message: "pairing is unavailable over web".to_owned(),
        })?;
        if join && !self.context.config.coordinator() {
            return Err(ApiError::InvalidArgument("Not a coordinator".into()).into());
        }
        drop(session);
        let _pairing = self.context.pairing.lock().await;
        let extra = self.context.authorized_keys_file.clone();
        let dirs = self.host.dirs.clone();
        let persisted = tokio::task::spawn_blocking(move || -> Result<bool, WireError> {
            // A shared key can become a direct pairing; only a direct grant
            // survives leaving the list. A join always needs its own token.
            let authorized = auth::directly_authorized(&dirs.config, id, extra.as_deref());
            if authorized && !join {
                return Ok(true);
            }
            let valid =
                auth::consume_pairing_token(&dirs.config, &token, join).map_err(|error| {
                    WireError::Io {
                        message: format!("consume pairing token: {error}"),
                    }
                })?;
            if !valid {
                return Ok(false);
            }
            if !authorized {
                auth::append_authorized(&dirs.config, id, &name).map_err(|error| {
                    WireError::Io {
                        message: format!("persist authorized client: {error}"),
                    }
                })?;
            }
            if join {
                coordinator::join(&dirs.data, id, name).map_err(ApiError::from)?;
            }
            Ok(true)
        })
        .await
        .map_err(|error| WireError::Internal {
            message: format!("pairing task: {error}"),
        })??;
        if !persisted {
            return Err(unauthorized("invalid or expired pairing token"));
        }
        self.session.lock().await.authorized = true;
        self.context.machines_changed();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        session::{cleanup_session, paired_session},
        test_future::pending,
        test_support::isolated,
    };
    use std::{fs, path::Path, process::Command};

    struct WorktreeFixture {
        scratch: tempfile::TempDir,
        host: Arc<Host>,
        context: Arc<ServerContext>,
        main: String,
        linked: String,
    }

    impl WorktreeFixture {
        fn new() -> Self {
            let scratch = tempfile::tempdir().unwrap();
            let main = scratch.path().join("main");
            let linked = scratch.path().join("linked");
            fs::create_dir(&main).unwrap();
            let git = |args: &[&str]| {
                let output = Command::new("git")
                    .current_dir(&main)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            };
            git(&["init", "-q"]);
            fs::write(main.join("tracked"), "initial\n").unwrap();
            git(&["add", "tracked"]);
            git(&[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "initial",
            ]);
            git(&[
                "worktree",
                "add",
                "-q",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD",
            ]);
            let host = Arc::new(
                Host::new(
                    axome_core::HostOptions::new(
                        axome_core::HostDirs::under(scratch.path()),
                        "test.db",
                    ),
                    Arc::new(|_| Ok(())),
                )
                .unwrap(),
            );
            let (events, _) = tokio::sync::broadcast::channel(4);
            let context = Arc::new(ServerContext::for_test(&host, events));
            Self {
                scratch,
                host,
                context,
                main: main.to_str().unwrap().into(),
                linked: linked.to_str().unwrap().into(),
            }
        }

        fn runtime<'a>(&'a self, session: &'a Arc<Mutex<Session>>) -> DispatchRuntime<'a> {
            DispatchRuntime {
                host: &self.host,
                context: &self.context,
                session,
            }
        }
    }

    impl Drop for WorktreeFixture {
        fn drop(&mut self) {
            self.host.shutdown();
        }
    }

    #[test]
    fn only_explicit_claims_block_removal_after_passive_discovery() {
        if isolated("dispatch::tests::only_explicit_claims_block_removal_after_passive_discovery")
            .is_none()
        {
            return;
        }
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let fixture = WorktreeFixture::new();
                let observer = Arc::new(paired_session("passive-discovery"));
                let caller = Arc::new(paired_session("mutation"));
                let writer = Arc::clone(&fixture.host.admission).write_owned().await;
                let mut brief = Box::pin(handle(
                    &fixture.host,
                    &fixture.context,
                    &observer,
                    Request::GitGetBrief {
                        path: fixture.linked.clone(),
                    },
                ));
                let mut resolve = Box::pin(handle(
                    &fixture.host,
                    &fixture.context,
                    &observer,
                    Request::FolderResolve {
                        path: fixture.linked.clone(),
                    },
                ));
                let mut get_index = Box::pin(handle(
                    &fixture.host,
                    &fixture.context,
                    &observer,
                    Request::ChatsList {},
                ));
                assert!(
                    pending(&mut brief).await,
                    "Git metadata bypassed exclusive admission"
                );
                assert!(
                    pending(&mut resolve).await,
                    "folder resolution bypassed exclusive admission"
                );
                assert!(
                    pending(&mut get_index).await,
                    "index read bypassed exclusive admission"
                );
                drop(writer);
                let (brief, resolve, get_index) = tokio::join!(brief, resolve, get_index);
                assert!(matches!(brief.unwrap(), Reply::GitGetBrief(_)));
                assert!(matches!(resolve.unwrap(), Reply::FolderResolve(_)));
                assert!(matches!(get_index.unwrap(), Reply::ChatsList(_)));
                assert!(!fixture
                    .host
                    .settings_paths_watched(Path::new(&fixture.linked)));
                let parent = fixture.scratch.path().to_str().unwrap().to_owned();
                let op = GitWorktreeOp::Remove {
                    worktree_path: fixture.linked.clone(),
                    force: false,
                };
                for explicit_claim in [true, false] {
                    for path in [&fixture.main, &fixture.linked] {
                        assert!(matches!(
                            handle(
                                &fixture.host,
                                &fixture.context,
                                &observer,
                                Request::GitGetBrief { path: path.clone() },
                            )
                            .await
                            .unwrap(),
                            Reply::GitGetBrief(_)
                        ));
                    }
                    for path in ["/", parent.as_str(), fixture.linked.as_str()] {
                        assert!(matches!(
                            handle(
                                &fixture.host,
                                &fixture.context,
                                &observer,
                                Request::FolderResolve {
                                    path: path.to_owned()
                                },
                            )
                            .await
                            .unwrap(),
                            Reply::FolderResolve(_)
                        ));
                    }
                    assert!(matches!(
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderListEntries {
                                path: parent.clone(),
                                show_hidden: false
                            },
                        )
                        .await
                        .unwrap(),
                        Reply::FolderListEntries(_)
                    ));
                    assert!(matches!(
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderPathRoot {
                                path: fixture.linked.clone()
                            },
                        )
                        .await
                        .unwrap(),
                        Reply::FolderPathRoot(_)
                    ));
                    assert!(
                        observer.lock().await.folders.is_empty(),
                        "passive discovery claimed unopened folders"
                    );
                    assert!(
                        fixture.context.folders.is_empty(),
                        "passive discovery left a transport owner"
                    );
                    if explicit_claim {
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderClaim {
                                folder_path: fixture.linked.clone(),
                            },
                        )
                        .await
                        .unwrap();
                        assert!(matches!(handle(
                            &fixture.host, &fixture.context, &caller,
                            Request::GitWorktree { path: fixture.main.clone(), op: op.clone() },
                        ).await, Err(WireError::InvalidArgument { message })
                            if message.contains("window/client")));
                        assert!(Path::new(&fixture.linked).is_dir());
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderRelease {
                                folder_path: fixture.linked.clone(),
                            },
                        )
                        .await
                        .unwrap();
                    } else {
                        assert!(matches!(
                            handle(
                                &fixture.host,
                                &fixture.context,
                                &caller,
                                Request::GitWorktree {
                                    path: fixture.main.clone(),
                                    op: op.clone()
                                },
                            )
                            .await
                            .unwrap(),
                            Reply::GitWorktree(GitWorktreeResult::Removed)
                        ));
                        assert!(!Path::new(&fixture.linked).exists());
                    }
                }
            });
    }

    #[test]
    fn admitted_blocking_work_outlives_response_and_does_not_reenter_reader() {
        if isolated(
            "dispatch::tests::admitted_blocking_work_outlives_response_and_does_not_reenter_reader",
        )
        .is_none()
        {
            return;
        }
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let fixture = WorktreeFixture::new();
                let session = Arc::new(paired_session("caller"));
                let folder = fixture
                    .runtime(&session)
                    .claim(&fixture.main, "path")
                    .await
                    .unwrap();
                let mut writer = Box::pin(Arc::clone(&fixture.host.admission).write_owned());
                assert!(pending(&mut writer).await);
                let (entered, started) = tokio::sync::oneshot::channel();
                let (release, resume) = std::sync::mpsc::channel();
                let host = Arc::clone(&fixture.host);
                let context = Arc::clone(&fixture.context);
                let caller = Arc::clone(&session);
                let response = tokio::spawn(async move {
                    let runtime = DispatchRuntime {
                        host: &host,
                        context: &context,
                        session: &caller,
                    };
                    runtime
                        .on_host_admitted(folder, move |host| {
                            let _ = entered.send(());
                            resume.recv_timeout(Duration::from_secs(5)).unwrap();
                            host.app_state_put("admission-result".into(), "true".into())
                        })
                        .await
                });
                tokio::time::timeout(Duration::from_secs(5), started)
                    .await
                    .unwrap()
                    .unwrap();
                response.abort();
                assert!(response.await.unwrap_err().is_cancelled());
                assert!(
                    pending(&mut writer).await,
                    "canceled response released active blocking work"
                );
                release.send(()).unwrap();
                let exclusive = tokio::time::timeout(Duration::from_secs(5), writer)
                    .await
                    .unwrap();
                assert_eq!(
                    fixture
                        .host
                        .app_state_get("admission-result".into())
                        .unwrap(),
                    Some("true".into())
                );
                drop(exclusive);
                fixture
                    .runtime(&session)
                    .folder_release(fixture.main.clone())
                    .await
                    .unwrap();
            });
    }

    #[test]
    fn descendant_owners_refuse_before_drain_and_disconnect_retains_tasks() {
        if isolated(
            "dispatch::tests::descendant_owners_refuse_before_drain_and_disconnect_retains_tasks",
        )
        .is_none()
        {
            return;
        }
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2).enable_all().build().unwrap().block_on(async {
                let fixture = WorktreeFixture::new();
                let caller = Arc::new(paired_session("caller"));
                let other = Arc::new(paired_session("other"));
                let linked = Path::new(&fixture.linked);
                fs::create_dir_all(linked.join(".axome")).unwrap();
                fs::create_dir(linked.join("sub")).unwrap();
                fs::write(linked.join(".axome/tasks.jsonc"), r#"{"version":1,"tasks":[
                    {"id":"long","label":"Long","command":"exec sh -c 'printf %s $$ > task.pid; exec sleep 60'"}
                ]}"#).unwrap();
                let runtime = fixture.runtime(&caller);
                runtime.tasks_start("retained".into(), fixture.linked.clone(), "long".into(),
                    None, 80, 24).await.unwrap();
                let fanout = fixture.context.runs.fanout("retained").unwrap();
                let (_, cancelled) = fanout.begin().unwrap();
                let (_, sibling_cancelled) = fanout.begin().unwrap();

                let unrelated = fixture.scratch.path().join("unrelated");
                fs::create_dir_all(unrelated.join(".axome")).unwrap();
                fs::copy(linked.join(".axome/tasks.jsonc"), unrelated.join(".axome/tasks.jsonc"))
                    .unwrap();
                let unrelated = unrelated.to_str().unwrap().to_owned();
                runtime.tasks_start("unrelated".into(), unrelated.clone(), "long".into(),
                    None, 80, 24).await.unwrap();
                let unrelated_fanout = fixture.context.runs.fanout("unrelated").unwrap();
                let (_, unrelated_cancelled) = unrelated_fanout.begin().unwrap();

                let pid_path = linked.join("task.pid");
                let pid = tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        if let Some(pid) = fs::read_to_string(&pid_path).ok()
                            .and_then(|pid| pid.parse::<libc::pid_t>().ok())
                        {
                            break pid;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.unwrap();
                fixture.runtime(&other).folder_claim(linked.join("sub").to_str().unwrap().into())
                    .await.unwrap();
                cleanup_session(&fixture.host, &fixture.context.folders, &caller)
                    .await.unwrap();
                assert_eq!(fixture.host.pty.run_state("retained"),
                    Some(axome_core::services::pty::PtyRunState::Live));
                let op = GitWorktreeOp::Remove { worktree_path: fixture.linked.clone(), force: true };
                let refused = runtime.git_worktree(fixture.main.clone(), op.clone()).await;
                assert!(matches!(refused, Err(WireError::InvalidArgument { message })
                    if message.contains("sub") && message.contains("window/client")));
                assert!(linked.is_dir());
                assert_eq!(fixture.host.pty.run_state("retained"),
                    Some(axome_core::services::pty::PtyRunState::Live),
                    "ownership refusal killed another client's retained task");
                assert!(Arc::ptr_eq(&fanout, &fixture.context.runs.fanout("retained").unwrap()));
                assert!(!*cancelled.borrow() && !*sibling_cancelled.borrow());
                assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "retained process was terminated");
                let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
                assert_ne!(stat.rsplit_once(')').unwrap().1.split_whitespace().next(), Some("Z"));
                fixture.runtime(&other).folder_release(linked.join("sub").to_str().unwrap().into())
                    .await.unwrap();
                // A failed start still leaves the actual folder claim to release;
                // destructive admission never subtracts the requesting client.
                assert!(matches!(runtime.tasks_start("missing".into(), fixture.linked.clone(),
                    "absent".into(), None, 80, 24).await,
                    Err(WireError::RunLaunchRejected { .. })));
                assert!(matches!(runtime.git_worktree(fixture.main.clone(), op.clone()).await,
                    Err(WireError::InvalidArgument { .. })));
                assert_eq!(fixture.host.pty.run_state("retained"),
                    Some(axome_core::services::pty::PtyRunState::Live));
                runtime.folder_release(fixture.linked.clone()).await.unwrap();
                assert_eq!(runtime.git_worktree_list(fixture.main.clone()).await.unwrap().worktrees.len(), 2);
                assert!(fixture.context.folders.is_empty(), "inventory reclaimed the route");
                assert!(matches!(runtime.git_worktree(fixture.main.clone(), op).await.unwrap(),
                    GitWorktreeResult::Removed));
                assert!(!linked.exists());
                assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "removal returned before process exit");
                assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
                assert!(fixture.host.pty.run_state("retained").is_none());
                assert!(fixture.context.runs.fanout("retained").is_none());
                assert!(*cancelled.borrow() && *sibling_cancelled.borrow());
                assert!(fanout.begin().is_none());

                assert!(Arc::ptr_eq(
                    &unrelated_fanout, &fixture.context.runs.fanout("unrelated").unwrap(),
                ));
                assert!(!*unrelated_cancelled.borrow());
                assert!(fixture.host.run_status("unrelated").unwrap().live);
                runtime.terminal_action(unrelated, "unrelated".into(), PtyKind::Task { task_id: "long".into() }, TerminalAction::Close).await.unwrap();
                assert!(fixture.context.runs.fanout("unrelated").is_none());
                assert!(*unrelated_cancelled.borrow());
                assert!(unrelated_fanout.begin().is_none());
            });
    }

    struct ResumeGit {
        fifo: Option<PathBuf>,
        entered: PathBuf,
    }

    impl Drop for ResumeGit {
        fn drop(&mut self) {
            if let Some(fifo) = self.fifo.take().filter(|_| self.entered.exists()) {
                let _ = fs::write(fifo, b"resume\n");
            }
        }
    }

    #[test]
    fn destructive_writer_outlives_response_and_fences_claim_start_and_file_read() {
        if isolated("dispatch::tests::destructive_writer_outlives_response_and_fences_claim_start_and_file_read").is_none() {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let fixture = WorktreeFixture::new();
                let session = Arc::new(paired_session("caller"));
                let real_git = Command::new("sh")
                    .args(["-c", "command -v git"])
                    .output()
                    .unwrap();
                assert!(real_git.status.success());
                let bin = fixture.scratch.path().join("bin");
                fs::create_dir(&bin).unwrap();
                let wrapper = bin.join("git");
                fs::write(
                    &wrapper,
                    "#!/bin/sh\ncase \" $* \" in\n *\" worktree remove \"*)\n\
                    printf ready > \"$AXOME_TEST_GIT_ENTERED\"\n\
                    read -r resume < \"$AXOME_TEST_GIT_FIFO\"\n ;;\nesac\n\
                    exec \"$AXOME_TEST_REAL_GIT\" \"$@\"\n",
                )
                .unwrap();
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
                let fifo = fixture.scratch.path().join("resume.fifo");
                assert!(Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .unwrap()
                    .success());
                let entered = fixture.scratch.path().join("entered");
                let real_git = std::str::from_utf8(&real_git.stdout)
                    .unwrap()
                    .trim()
                    .to_owned();
                axome_core::services::env::EnvironmentService::update_base_for_tests(|env| {
                    env.insert("AXOME_TEST_REAL_GIT".into(), real_git);
                    env.insert("AXOME_TEST_GIT_FIFO".into(), fifo.display().to_string());
                    env.insert(
                        "AXOME_TEST_GIT_ENTERED".into(),
                        entered.display().to_string(),
                    );
                    let path = format!("{}:{}", bin.display(), env["PATH"]);
                    env.insert("PATH".into(), path);
                });
                let mut resume = ResumeGit {
                    fifo: Some(fifo),
                    entered: entered.clone(),
                };
                let host = Arc::clone(&fixture.host);
                let context = Arc::clone(&fixture.context);
                let caller = Arc::clone(&session);
                let main = fixture.main.clone();
                let worktree_path = fixture.linked.clone();
                let response = tokio::spawn(async move {
                    handle(
                        &host,
                        &context,
                        &caller,
                        Request::GitWorktree {
                            path: main,
                            op: GitWorktreeOp::Remove {
                                worktree_path,
                                force: false,
                            },
                        },
                    )
                    .await
                });
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !entered.exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                response.abort();
                assert!(response.await.unwrap_err().is_cancelled());
                assert!(Arc::clone(&fixture.host.admission)
                    .try_read_owned()
                    .is_err());
                let runtime = fixture.runtime(&session);
                let mut claim = Box::pin(runtime.folder_claim(fixture.linked.clone()));
                let mut start = Box::pin(runtime.tasks_start(
                    "late".into(),
                    fixture.linked.clone(),
                    "any".into(),
                    None,
                    80,
                    24,
                ));
                let mut file =
                    Box::pin(runtime.file_read(fixture.linked.clone(), "tracked.txt".into()));
                assert!(pending(&mut claim).await);
                assert!(pending(&mut start).await);
                assert!(pending(&mut file).await);
                assert!(session.lock().await.folders.is_empty());
                let fifo = resume.fifo.take().unwrap();
                tokio::task::spawn_blocking(move || fs::write(fifo, b"resume\n"))
                    .await
                    .unwrap()
                    .unwrap();
                // Fair admission grants these queued readers before the next
                // writer. Poll them too so they revalidate the removed root and
                // release their permits instead of parking an unpolled grant.
                let (claimed, started, read, exclusive) =
                    tokio::time::timeout(Duration::from_secs(5), async {
                        tokio::join!(
                            claim,
                            start,
                            file,
                            Arc::clone(&fixture.host.admission).write_owned(),
                        )
                    })
                    .await
                    .unwrap();
                assert!(!Path::new(&fixture.linked).exists());
                drop(exclusive);
                assert!(matches!(claimed, Err(WireError::NotFound { .. })));
                assert!(matches!(started, Err(WireError::NotFound { .. })));
                assert!(matches!(read, Err(WireError::NotFound { .. })));
                assert!(session.lock().await.folders.is_empty());
                assert!(fixture.context.folders.is_empty());
            });
    }
}
