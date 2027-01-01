use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf};

pub const DEFAULT_SERVER_PORT: u16 = 7420;

pub const SERVER_CONFIG_FILE: &str = "server.jsonc";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Supervision {
    #[default]
    ProcessGroup,
    Cgroup,
}

/// Declarative `axome-share` host in `server.jsonc`.
/// On a coordinator (`coordinator: true`), declared share hosts are also shared
/// with the fleet and authorized to sync publishers without pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShareHostConfig {
    /// Share host's 64-hex machine ID (`axome-share id`).
    pub id: String,
    /// Public wildcard base domain (e.g. `"share.example.org"`).
    pub base_domain: String,
    /// Optional direct `host:port` hints for the `axome-share` iroh control plane.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Optional relays for reaching this share host.
    #[serde(default)]
    pub relays: Vec<RelayConfig>,
}

/// Declarative coordinator target in `server.jsonc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FollowConfig {
    /// Coordinator's 64-hex machine ID.
    pub id: String,
    /// Local display name for the coordinator.
    pub name: String,
    /// Optional `host:port` hints; omit or empty when using a shared relay.
    #[serde(default)]
    pub addresses: Vec<String>,
}

/// `server.jsonc`: how `axome-server` listens and admits clients. Separate from
/// `settings.jsonc`, which paired clients can edit over RPC.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ServerConfig {
    /// Accept connections from other machines. Default false.
    pub network: bool,
    /// UDP address for other machines, used when `network` is on. Default 0.0.0.0:7420.
    pub listen: SocketAddr,
    /// Relays this machine uses to reach and be reached by machines on other networks.
    pub relays: Vec<RelayConfig>,
    /// Ask the router to forward the listen port (UPnP, PCP, NAT-PMP). Default false.
    pub port_mapping: bool,
    /// Manage a shared machine list. Requires `network`.
    pub coordinator: bool,
    /// Static coordinator roster entries, keyed by display name (`{ "<name>": "<64 hex id>" }`).
    /// Requires `coordinator: true`. Merged as read-only members alongside `members.json`.
    pub members: BTreeMap<String, String>,
    /// Declarative coordinator to follow without a join link.
    /// Mutually exclusive with `coordinator: true`.
    pub follow: Option<FollowConfig>,
    /// Declarative `axome-share` hosts, keyed by display name.
    /// On a coordinator, these are automatically shared with the fleet and authorized to sync publishers.
    pub share_hosts: BTreeMap<String, ShareHostConfig>,
    /// Extra `host:port` to share alongside direct addresses.
    pub advertise_address: Option<String>,
    /// Absolute path to a provisioned private key PEM, see `axome-server keygen`.
    pub identity_file: Option<PathBuf>,
    /// Absolute path to a read-only list of trusted machines, one `<64 hex id> [name]` per line.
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
    pub network: bool,
    pub listen: String,
    pub listen_overridden: bool,
    pub coordinator: bool,
    pub config_path: String,
    pub writable: bool,
    pub restart_required: bool,
    pub relays: Vec<RelayView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RelayConfig {
    /// `https://host[:port]` or `http://host[:port]`.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Absolute path to a file holding the token. Mutually exclusive with `token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_file: Option<PathBuf>,
    /// SHA-256 of the relay's certificate (DER), 64 hex. Needed for a self-signed relay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// QUIC address-discovery port. Default 7842. Ignored for http URLs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quic_port: Option<u16>,
}

/// A relay as handed to another machine or shown to a client: token resolved, no file path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedRelay {
    pub url: String,
    pub token: Option<String>,
    pub pin: Option<String>,
    pub quic_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayView {
    pub url: String,
    pub pin: Option<String>,
    pub has_token: bool,
    pub quic_port: Option<u16>,
    /// Came from the coordinator; not editable here.
    pub managed: bool,
    pub home: bool,
    pub connected: bool,
    pub error: Option<String>,
}

/// What a relay's TLS endpoint presents. No pin for http URLs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayProbe {
    pub trusted: bool,
    pub pin: Option<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            network: false,
            listen: SocketAddr::from(([0, 0, 0, 0], DEFAULT_SERVER_PORT)),
            relays: Vec::new(),
            port_mapping: false,
            coordinator: false,
            members: BTreeMap::new(),
            follow: None,
            share_hosts: BTreeMap::new(),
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
