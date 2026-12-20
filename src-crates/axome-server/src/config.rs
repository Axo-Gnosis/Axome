use crate::endpoint::{parse_relay, Network};
use crate::{
    context::{on_host, ServerContext},
    machines, membership,
};
use anyhow::{anyhow, bail, ensure, Context};
use axome_client::{Identity, MachineId};
use axome_core::{errors::ApiError, services::settings::patch_jsonc_key, Host};
use axome_protocol::{
    rpc::WireError,
    server_config::{
        RelayConfig, RelayProbe, RelayView, ServerConfig, ServerConfigView, SharedRelay, WebConfig,
        SERVER_CONFIG_FILE,
    },
};
use parking_lot::RwLock;
use serde_json::Value;
use std::{
    collections::HashSet,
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
    Ok(config)
}

fn validate_relays(relays: &[RelayConfig]) -> anyhow::Result<()> {
    let mut urls = HashSet::new();
    for relay in relays {
        let parsed = parse_relay(&relay.url, relay.pin.as_deref(), relay.quic_port)?;
        ensure!(
            urls.insert(parsed.url),
            "duplicate relay URL: {}",
            relay.url
        );
        if let Some(path) = &relay.token_file {
            ensure!(
                relay.token.is_none(),
                "set either token or tokenFile, not both"
            );
            ensure!(path.is_absolute(), "tokenFile must be an absolute path");
        }
    }
    Ok(())
}

pub(crate) fn shared(relay: &RelayConfig) -> anyhow::Result<SharedRelay> {
    let token = match &relay.token_file {
        Some(path) => Some(
            fs::read_to_string(path)
                .with_context(|| format!("read relay token {}", path.display()))?
                .trim()
                .to_owned(),
        ),
        None => relay.token.clone(),
    };
    Ok(SharedRelay {
        url: relay.url.clone(),
        token,
        pin: relay.pin.clone(),
        quic_port: relay.quic_port,
    })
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
        }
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
            writable: writable(&self.path),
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
        if !writable(&self.path) {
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
    Ok(crate::endpoint::probe_relay(&url)
        .await
        .map_err(|e| ApiError::InvalidArgument(format!("relay {url}: {e:#}")))?)
}

fn writable(path: &Path) -> bool {
    let target = match path.symlink_metadata() {
        Ok(_) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        Err(_) => return false,
    };
    let Ok(resolved) = target.canonicalize() else {
        return false;
    };
    let Ok(metadata) = resolved.metadata() else {
        return false;
    };
    if resolved.starts_with("/nix/store") || metadata.permissions().readonly() {
        return false;
    }
    let Ok(name) = std::ffi::CString::new(resolved.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: name is a live, NUL-terminated path for the duration of access().
    unsafe { libc::access(name.as_ptr(), libc::W_OK) == 0 }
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
}
