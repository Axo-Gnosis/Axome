use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, path::PathBuf};

pub const DEFAULT_SERVER_PORT: u16 = 7420;

pub const SERVER_CONFIG_FILE: &str = "server.jsonc";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Supervision {
    #[default]
    ProcessGroup,
    Cgroup,
}

/// `server.jsonc`: how `axome-server` listens and admits clients. Separate from
/// `settings.jsonc`, which paired clients can edit over RPC.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ServerConfig {
    /// UDP `host:port` for clients. Defaults to loopback (`127.0.0.1:7420`).
    pub listen: SocketAddr,
    /// Manage a shared machine list. Requires a non-loopback listener.
    pub coordinator: bool,
    /// Reachable host:port to share instead of the observed IP and listen port.
    pub advertise_address: Option<String>,
    /// Absolute path to a provisioned identity (certificate + private key PEM,
    /// see `axome-server keygen`), like sshd's `HostKey`. Unset means
    /// `<config-dir>/server.pem`, generated on first start.
    pub identity_file: Option<PathBuf>,
    /// Absolute path to a read-only list of trusted client fingerprints, one
    /// `SHA256:<hex> [name]` per line, checked alongside paired clients.
    pub authorized_keys_file: Option<PathBuf>,
    /// Show the Axome icon when a desktop tray is available.
    pub tray: bool,
    /// Command process supervision; cgroup requires delegated cgroup access.
    pub supervision: Supervision,
    /// Serves the browser frontend when present. It has no authentication and
    /// grants the server user's full authority: keep it on loopback.
    pub web: Option<WebConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfigView {
    pub machine_id: String,
    pub machine_name: String,
    pub listen: String,
    pub network: bool,
    pub coordinator: bool,
    pub config_path: String,
    pub writable: bool,
    pub listen_overridden: bool,
    pub restart_required: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], DEFAULT_SERVER_PORT)),
            coordinator: false,
            advertise_address: None,
            identity_file: None,
            authorized_keys_file: None,
            tray: true,
            supervision: Supervision::default(),
            web: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct WebConfig {
    /// TCP `host:port` for the browser frontend.
    pub listen: SocketAddr,
    /// Built frontend directory; relative paths resolve against this file's
    /// directory. Packaged launchers supply a default.
    pub assets_dir: Option<PathBuf>,
    /// Origins (`http(s)://host[:port]`) trusted besides the page's own, for a
    /// frontend served elsewhere such as the Vite dev server. Anything listed
    /// gets the same unauthenticated authority as the page.
    pub allowed_origins: Vec<String>,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 7421)),
            assets_dir: None,
            allowed_origins: Vec::new(),
        }
    }
}
