use crate::endpoint::Network;
use crate::{
    context::{on_host, ServerContext},
    machines, membership,
};
use anyhow::{anyhow, bail, ensure, Context};
use axome_client::{
    relay::{resolve_relay, validate_relays},
    Identity, MachineId,
};
use axome_core::{
    errors::ApiError,
    services::settings::{is_config_path_writable, patch_jsonc_key},
    Host,
};
use axome_protocol::{
    rpc::WireError,
    server_config::{
        FollowConfig, RelayConfig, RelayProbe, RelayView, ServerConfig, ServerConfigView,
        ShareHostConfig, SharedRelay, WebConfig, SERVER_CONFIG_FILE,
    },
    share::SharedShareHost,
};
use parking_lot::RwLock;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

pub fn default_path(config_dir: &Path) -> PathBuf {
    config_dir.join(SERVER_CONFIG_FILE)
}

/// A missing file means defaults: a fresh install needs no config.
pub fn load(path: &Path) -> anyhow::Result<ServerConfig> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ServerConfig::default())
        }
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if raw.trim().is_empty() {
        return Ok(ServerConfig::default());
    }
    let value = jsonc_parser::parse_to_serde_value::<Value>(&raw, &Default::default())
        .map_err(|error| anyhow!("parse {}: {error}", path.display()))?;
    let config: ServerConfig = serde_json::from_value(value)
        .map_err(|error| anyhow!("invalid {}: {error}", path.display()))?;
    validate(&config)?;
    Ok(config)
}

fn validate(config: &ServerConfig) -> anyhow::Result<()> {
    for (field, file) in [
        ("identityFile", &config.identity_file),
        ("authorizedKeysFile", &config.authorized_keys_file),
    ] {
        if let Some(file) = file {
            ensure!(file.is_absolute(), "{field} must be an absolute path");
        }
    }
    validate_relays(&config.relays)?;
    if let Some(address) = &config.advertise_address {
        ensure!(
            axome_protocol::pairing::valid_address(address),
            "invalid advertiseAddress: expected host:port"
        );
    }
    if !config.members.is_empty() {
        ensure!(config.coordinator, "members requires \"coordinator\": true");
        let mut seen = HashSet::new();
        for (name, id) in &config.members {
            validate_declared_name(name)?;
            let parsed = axome_client::parse_id(id)
                .with_context(|| format!("invalid members.{name} machine id"))?;
            ensure!(seen.insert(parsed), "duplicate machine id {id} in members");
        }
    }
    if let Some(follow) = &config.follow {
        ensure!(
            !config.coordinator,
            "a coordinator cannot follow another coordinator"
        );
        validate_declared_name(&follow.name)?;
        axome_client::parse_id(&follow.id).context("invalid follow.id machine id")?;
        for address in &follow.addresses {
            ensure!(
                axome_protocol::pairing::valid_address(address),
                "invalid follow.addresses entry {address:?}: expected host:port"
            );
        }
    }
    if !config.share_hosts.is_empty() {
        let mut seen = HashSet::new();
        for (name, host) in &config.share_hosts {
            validate_declared_name(name)?;
            let parsed = axome_client::parse_id(&host.id)
                .with_context(|| format!("invalid shareHosts.{name}.id machine id"))?;
            ensure!(
                seen.insert(parsed),
                "duplicate share host id {} in shareHosts",
                host.id
            );
            ensure!(
                axome_protocol::pairing::valid_domain(&host.base_domain),
                "invalid shareHosts.{name}.baseDomain {:?}",
                host.base_domain
            );
            for address in &host.addresses {
                ensure!(
                    axome_protocol::pairing::valid_address(address),
                    "invalid shareHosts.{name}.addresses entry {address:?}: expected host:port"
                );
            }
            validate_relays(&host.relays)
                .with_context(|| format!("invalid shareHosts.{name}.relays"))?;
        }
    }
    Ok(())
}

pub(crate) fn validate_self_id(config: &ServerConfig, self_id: &str) -> anyhow::Result<()> {
    ensure!(
        !config
            .members
            .values()
            .any(|member_id| member_id == self_id),
        "members cannot include this machine's own id"
    );
    if let Some(follow) = &config.follow {
        ensure!(
            follow.id != self_id,
            "follow cannot point to this machine's own id"
        );
    }
    ensure!(
        !config.share_hosts.values().any(|host| host.id == self_id),
        "shareHosts cannot include this machine's own id"
    );
    Ok(())
}

fn validate_declared_name(name: &str) -> anyhow::Result<()> {
    ensure!(
        axome_protocol::pairing::valid_machine_name(name),
        "invalid machine name {name:?}: must match [A-Za-z0-9_-]+"
    );
    Ok(())
}

pub(crate) fn shared(relay: &RelayConfig) -> anyhow::Result<SharedRelay> {
    Ok(resolve_relay(relay)?)
}

/// Where the service was asked to accept other machines and where it did.
/// Only `NetworkSlot::listen` records it, so it always matches the slot.
#[derive(Clone, Copy)]
pub(crate) struct Listening {
    pub requested: SocketAddr,
    pub bound: Option<SocketAddr>,
}

pub(crate) struct RunningConfig {
    pub machine_id: String,
    pub path: PathBuf,
    coordinator: AtomicBool,
    pub port_mapping: bool,
    listening: RwLock<Listening>,
    relays: RwLock<Vec<RelayConfig>>,
    pub advertise_address: Option<String>,
    /// `--listen`: network access is on at this address and cannot be switched.
    pub listen_override: Option<SocketAddr>,
    pub authorized_keys_file: Option<PathBuf>,
    /// Declared coordinator members from `server.jsonc`, keyed by machine ID -> name.
    pub declared_members: BTreeMap<String, String>,
    /// Declared coordinator to follow from `server.jsonc`.
    pub follow: Option<FollowConfig>,
    /// Declared `axome-share` hosts from `server.jsonc`, keyed by display name.
    pub declared_share_hosts: BTreeMap<String, ShareHostConfig>,
}

pub(crate) fn machine_name() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| fs::read_to_string("/etc/hostname"))
        .map(|name| name.trim().to_owned())
        .unwrap_or_else(|_| "localhost".into())
}

impl RunningConfig {
    pub fn new(
        id: MachineId,
        path: PathBuf,
        listen_override: Option<SocketAddr>,
        loaded: &ServerConfig,
    ) -> Self {
        Self {
            machine_id: id.to_string(),
            path,
            listen_override,
            coordinator: AtomicBool::new(loaded.coordinator),
            port_mapping: loaded.port_mapping,
            advertise_address: loaded.advertise_address.clone(),
            listening: RwLock::new(Listening {
                requested: listen_override.unwrap_or(loaded.listen),
                bound: None,
            }),
            relays: RwLock::new(loaded.relays.clone()),
            authorized_keys_file: loaded.authorized_keys_file.clone(),
            declared_members: loaded
                .members
                .iter()
                .map(|(name, id)| (id.clone(), name.clone()))
                .collect(),
            follow: loaded.follow.clone(),
            declared_share_hosts: loaded.share_hosts.clone(),
        }
    }

    pub fn is_declared_member(&self, id: &str) -> bool {
        self.declared_members.contains_key(id)
    }

    pub fn is_followed(&self, id: &str) -> bool {
        self.follow.as_ref().is_some_and(|f| f.id == id)
    }

    pub fn is_declared_share_host(&self, id: &str) -> bool {
        self.declared_share_hosts.values().any(|h| h.id == id)
    }

    pub fn resolved_share_hosts(&self) -> anyhow::Result<Vec<SharedShareHost>> {
        self.declared_share_hosts
            .iter()
            .map(|(name, host)| {
                let relays = host
                    .relays
                    .iter()
                    .map(shared)
                    .collect::<anyhow::Result<Vec<_>>>()?;
                Ok(SharedShareHost {
                    id: host.id.clone(),
                    name: name.clone(),
                    base_domain: host.base_domain.clone(),
                    addresses: host.addresses.clone(),
                    relays,
                })
            })
            .collect()
    }

    /// Network access is on exactly when the service is bound for other machines.
    pub fn network(&self) -> bool {
        self.bound().is_some()
    }
    pub fn coordinator(&self) -> bool {
        self.coordinator.load(Ordering::Acquire)
    }
    pub fn bound(&self) -> Option<SocketAddr> {
        self.listening.read().bound
    }

    pub(crate) fn set_listening(&self, listening: Listening) {
        *self.listening.write() = listening;
    }

    pub fn addresses(&self, network: &Network, host: Option<String>) -> Vec<String> {
        let mut addresses = Vec::new();
        for address in host
            .into_iter()
            .chain(self.advertise_address.clone())
            .chain(network.direct_addresses())
        {
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        addresses
    }

    pub fn own_relays(&self) -> anyhow::Result<Vec<SharedRelay>> {
        self.relays.read().iter().map(shared).collect()
    }

    pub fn effective(&self, managed: Vec<SharedRelay>) -> anyhow::Result<Vec<SharedRelay>> {
        let mut relays = self.own_relays()?;
        let mut urls: HashSet<_> = relays
            .iter()
            .map(|r| r.url.parse::<iroh::RelayUrl>())
            .collect::<Result<_, _>>()?;
        for relay in managed {
            if urls.insert(relay.url.parse()?) {
                relays.push(relay);
            }
        }
        Ok(relays)
    }

    pub async fn view(&self, context: &ServerContext) -> Result<ServerConfigView, ApiError> {
        let home = context
            .network
            .current()
            .await
            .map(|n| n.home_relays())
            .unwrap_or_default();
        let config = load(&self.path)?;
        let listen = self.listen_override.unwrap_or(config.listen);
        let listening = *self.listening.read();
        let own = self.relays.read().len();
        let relays = self
            .effective(membership::relays(&context.dirs.data)?)?
            .into_iter()
            .enumerate()
            .map(|(index, relay)| {
                let status = home.iter().find(|(url, ..)| *url == relay.url);
                RelayView {
                    url: relay.url,
                    pin: relay.pin,
                    has_token: relay.token.is_some(),
                    quic_port: relay.quic_port,
                    managed: index >= own,
                    home: status.is_some(),
                    connected: status.is_some_and(|s| s.1),
                    error: status.and_then(|s| s.2.clone()),
                }
            })
            .collect();
        Ok(ServerConfigView {
            machine_id: self.machine_id.clone(),
            machine_name: machine_name(),
            coordinator: self.coordinator(),
            listen: listening.bound.unwrap_or(listen).to_string(),
            network: listening.bound.is_some(),
            config_path: self.path.to_string_lossy().into_owned(),
            writable: is_config_path_writable(&self.path),
            listen_overridden: self.listen_override.is_some(),
            restart_required: self.coordinator() != config.coordinator
                || self.port_mapping != config.port_mapping
                || (self.listen_override.is_none()
                    && (listening.bound.is_some() != config.network
                        || listen != listening.requested)),
            relays,
        })
    }

    pub fn write_network(&self, enabled: bool) -> Result<(), ApiError> {
        self.patch("network", enabled.then_some(Value::Bool(true)))
    }

    pub fn write_coordinator(&self, enabled: bool) -> Result<(), ApiError> {
        self.patch("coordinator", enabled.then_some(Value::Bool(true)))?;
        self.coordinator.store(enabled, Ordering::Release);
        Ok(())
    }

    pub fn set_relay(&self, relay: RelayConfig) -> Result<(), ApiError> {
        let mut relays = load(&self.path)?.relays;
        if let Some(entry) = relays.iter_mut().find(|r| r.url == relay.url) {
            *entry = relay;
        } else {
            relays.push(relay);
        }
        self.write_relays(relays)
    }

    pub fn remove_relay(&self, url: String) -> Result<(), ApiError> {
        let mut relays = load(&self.path)?.relays;
        let index = relays
            .iter()
            .position(|r| r.url == url)
            .ok_or_else(|| ApiError::InvalidArgument("No such relay".into()))?;
        relays.remove(index);
        self.write_relays(relays)
    }

    fn write_relays(&self, relays: Vec<RelayConfig>) -> Result<(), ApiError> {
        validate_relays(&relays).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        for relay in &relays {
            shared(relay)?;
        }
        self.patch(
            "relays",
            (!relays.is_empty()).then(|| serde_json::json!(relays)),
        )?;
        *self.relays.write() = relays;
        Ok(())
    }

    fn patch(&self, key: &str, value: Option<Value>) -> Result<(), ApiError> {
        if !is_config_path_writable(&self.path) {
            return Err(ApiError::InvalidArgument(format!(
                "Read-only config file: {}",
                self.path.display()
            )));
        }
        patch_jsonc_key(&self.path, key, value)?;
        Ok(())
    }
}

/// Runs `op` on the running config off the async runtime, under host admission.
async fn on_config<T: Send + 'static>(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    op: impl FnOnce(&RunningConfig) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, WireError> {
    let context = Arc::clone(context);
    on_host(host, move |_| op(&context.config)).await
}

async fn current(context: &Arc<ServerContext>) -> Result<ServerConfigView, WireError> {
    Ok(context.config.view(context).await?)
}

pub(crate) async fn get(context: &Arc<ServerContext>) -> Result<ServerConfigView, WireError> {
    let _edit = context.config_edit.lock().await;
    current(context).await
}

pub(crate) async fn set_network(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    enabled: bool,
) -> Result<ServerConfigView, WireError> {
    let _edit = context.config_edit.lock().await;
    apply_network(host, context, enabled).await?;
    current(context).await
}

async fn apply_network(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    enabled: bool,
) -> Result<(), WireError> {
    let config = &context.config;
    if config.listen_override.is_some() {
        return Err(ApiError::InvalidArgument("Network access is set by --listen".into()).into());
    }
    if !enabled && config.coordinator() {
        return Err(ApiError::InvalidArgument("Turn off the coordinator first".into()).into());
    }
    let previous = on_config(host, context, move |config| {
        let previous = load(&config.path)?;
        config.write_network(enabled)?;
        Ok(previous)
    })
    .await?;
    let listen = previous.listen;
    // Unchanged state is a no-op: a hand-edited address waits for a restart.
    if config.network() != enabled {
        if let Err(error) = context.network.listen(host, context, listen, enabled).await {
            config.write_network(previous.network)?;
            return Err(
                ApiError::InvalidArgument(format!("Cannot listen on {listen}: {error}")).into(),
            );
        }
    }
    context.config_changed();
    Ok(())
}

pub(crate) async fn set_coordinator(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    enabled: bool,
) -> Result<ServerConfigView, WireError> {
    let _edit = context.config_edit.lock().await;
    let _joining = context.membership.lock().await;
    if !enabled && !context.config.declared_members.is_empty() {
        return Err(ApiError::InvalidArgument(
            "Remove `members` from server.jsonc before turning off the coordinator.".into(),
        )
        .into());
    }
    if enabled && machines::membership(host, context).await?.is_some() {
        return Err(
            ApiError::InvalidArgument("Leave the managed machine list first.".into()).into(),
        );
    }
    if enabled && !context.config.network() {
        apply_network(host, context, true).await?;
    }
    // Serialize authority changes with invitations and roster commits.
    {
        let _pairing = context.pairing.lock().await;
        on_config(host, context, move |config| {
            config.write_coordinator(enabled)
        })
        .await?;
    }
    context.config_changed();
    context.machines_changed();
    current(context).await
}

pub(crate) async fn set_relay(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    relay: RelayConfig,
) -> Result<ServerConfigView, WireError> {
    edit_relays(host, context, move |config| config.set_relay(relay)).await
}

pub(crate) async fn remove_relay(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    url: String,
) -> Result<ServerConfigView, WireError> {
    edit_relays(host, context, move |config| config.remove_relay(url)).await
}

async fn edit_relays(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    edit: impl FnOnce(&RunningConfig) -> Result<(), ApiError> + Send + 'static,
) -> Result<ServerConfigView, WireError> {
    let _edit = context.config_edit.lock().await;
    on_config(host, context, edit).await?;
    context.config_changed();
    if context.config.coordinator() {
        context.machines_changed();
    }
    context
        .network
        .refresh_relays(context)
        .await
        .map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
    current(context).await
}

pub(crate) async fn probe_relay(url: String) -> Result<RelayProbe, WireError> {
    Ok(axome_client::relay::probe_relay(&url)
        .await
        .map_err(|e| ApiError::InvalidArgument(format!("relay {url}: {e}")))?)
}

/// The service's key: the provisioned `identityFile`, else one
/// generated in the config dir on first use.
pub fn identity(config_dir: &Path, config: &ServerConfig) -> anyhow::Result<Identity> {
    Ok(match &config.identity_file {
        Some(path) => Identity::load(path)?,
        None => Identity::load_or_generate(config_dir, "server")?,
    })
}

/// `web.assetsDir` wins over the launcher-supplied default.
pub fn resolve_web_assets(
    web: &WebConfig,
    config_path: &Path,
    default: Option<&Path>,
) -> anyhow::Result<PathBuf> {
    let path = match (&web.assets_dir, default) {
        (Some(dir), _) => {
            ensure!(
                !dir.as_os_str().is_empty(),
                "web.assetsDir must not be empty"
            );
            config_path
                .parent()
                .map_or_else(|| dir.clone(), |base| base.join(dir))
        }
        (None, Some(dir)) => dir.to_path_buf(),
        (None, None) => {
            bail!("web.assetsDir is required; packaged launchers pass --web-assets-dir")
        }
    };
    ensure!(
        path.is_dir(),
        "web assets directory is invalid: {}",
        path.display()
    );
    let index = path.join("index.html");
    ensure!(
        index.is_file(),
        "web index.html is not a file: {}",
        index.display()
    );
    fs::File::open(&index)
        .with_context(|| format!("read web index.html at {}", index.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonc_config_resolves_relative_assets() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join(SERVER_CONFIG_FILE);
        fs::create_dir_all(dir.path().join("web")).unwrap();
        fs::write(dir.path().join("web/index.html"), "<html></html>").unwrap();

        assert!(load(&config_path).unwrap().web.is_none());
        fs::write(
            &config_path,
            "{\n  // comments are fine\n  \"web\": { \"assetsDir\": \"web\" }\n}\n",
        )
        .unwrap();
        let config = load(&config_path).unwrap();
        let web = config.web.as_ref().unwrap();
        assert!(web.listen.ip().is_loopback());
        assert_eq!(
            resolve_web_assets(web, &config_path, Some(Path::new("/launcher/default"))).unwrap(),
            dir.path().join("web")
        );
    }

    #[test]
    fn relative_key_paths_and_unknown_fields_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join(SERVER_CONFIG_FILE);
        fs::write(&config_path, r#"{ "identityFile": "server.pem" }"#).unwrap();
        assert!(load(&config_path)
            .unwrap_err()
            .to_string()
            .contains("absolute"));
        fs::write(&config_path, r#"{ "auth_token": "inline" }"#).unwrap();
        assert!(load(&config_path)
            .unwrap_err()
            .to_string()
            .contains("unknown field"));
    }

    #[test]
    fn declarative_fleet_validation_rejects_invalid_and_self_entries() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join(SERVER_CONFIG_FILE);
        let id_a = iroh::SecretKey::from_bytes(&[1; 32]).public().to_string();
        let id_b = iroh::SecretKey::from_bytes(&[2; 32]).public().to_string();

        // members requires coordinator: true
        fs::write(
            &config_path,
            serde_json::json!({ "members": { "norion": id_a } }).to_string(),
        )
        .unwrap();
        assert!(load(&config_path)
            .unwrap_err()
            .to_string()
            .contains("coordinator"));

        // coordinator + follow mutually exclusive
        fs::write(
            &config_path,
            serde_json::json!({
                "coordinator": true,
                "follow": { "id": id_a, "name": "nimbus" }
            })
            .to_string(),
        )
        .unwrap();
        assert!(load(&config_path)
            .unwrap_err()
            .to_string()
            .contains("follow"));

        // duplicate member IDs rejected
        fs::write(
            &config_path,
            serde_json::json!({
                "coordinator": true,
                "members": { "a": id_a, "b": id_a }
            })
            .to_string(),
        )
        .unwrap();
        assert!(load(&config_path)
            .unwrap_err()
            .to_string()
            .contains("duplicate"));

        // duplicate share host IDs rejected
        fs::write(
            &config_path,
            serde_json::json!({
                "shareHosts": {
                    "one": { "id": id_b, "baseDomain": "a.example.org" },
                    "two": { "id": id_b, "baseDomain": "b.example.org" }
                }
            })
            .to_string(),
        )
        .unwrap();
        assert!(load(&config_path)
            .unwrap_err()
            .to_string()
            .contains("duplicate"));

        // self-ID checks for members, follow, shareHosts
        let cfg = ServerConfig {
            coordinator: true,
            members: BTreeMap::from([("self".into(), id_a.clone())]),
            ..Default::default()
        };
        assert!(validate_self_id(&cfg, &id_a).is_err());

        let cfg = ServerConfig {
            follow: Some(FollowConfig {
                id: id_a.clone(),
                name: "self".into(),
                addresses: vec![],
            }),
            ..Default::default()
        };
        assert!(validate_self_id(&cfg, &id_a).is_err());

        let cfg = ServerConfig {
            share_hosts: BTreeMap::from([(
                "self".into(),
                ShareHostConfig {
                    id: id_a.clone(),
                    base_domain: "share.example.org".into(),
                    addresses: vec![],
                    relays: vec![],
                },
            )]),
            ..Default::default()
        };
        assert!(validate_self_id(&cfg, &id_a).is_err());
    }
}
