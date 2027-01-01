//! Configuration and XDG directory resolution for `axome-share`.

use anyhow::{anyhow, ensure, Context};
use axome_client::{
    parse_id,
    relay::{parse_relay, resolve_relays, validate_relays},
    Identity,
};
use axome_protocol::{
    local::xdg_dir,
    pairing::{valid_address, valid_domain},
    server_config::RelayConfig,
    share::{
        CoordinatorMirrorSpec, ShareHostLimits, DEFAULT_MAX_ARTIFACT_BYTES,
        DEFAULT_MAX_FILES_PER_ARTIFACT, DEFAULT_SHARE_HTTP_PORT, DEFAULT_SHARE_IROH_PORT,
    },
};
use ipnet::IpNet;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

pub const SHARE_CONFIG_FILE: &str = "share.jsonc";
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_MAX_VERSIONS_PER_ARTIFACT: Option<u32> = Some(10);
pub const DEFAULT_UNLOCK_ATTEMPTS_PER_MINUTE: u32 = 10;

/// Configuration and data directories for an `axome-share` instance.
#[derive(Debug, Clone)]
pub struct ShareDirs {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl ShareDirs {
    /// Resolve directories from explicit CLI overrides, consulting XDG/`HOME`
    /// only for whichever directory was omitted.
    pub fn resolve(
        config_override: Option<PathBuf>,
        data_override: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let config = match config_override {
            Some(dir) => dir,
            None => xdg_dir("XDG_CONFIG_HOME", ".config", "axome-share")
                .map_err(|error| anyhow!("cannot determine config directory: {error}"))?,
        };
        let data = match data_override {
            Some(dir) => dir,
            None => xdg_dir("XDG_DATA_HOME", ".local/share", "axome-share")
                .map_err(|error| anyhow!("cannot determine data directory: {error}"))?,
        };
        Ok(Self { config, data })
    }

    /// Place both config and data under a single directory root (for tests).
    pub fn under(root: &Path) -> Self {
        Self {
            config: root.join("config"),
            data: root.join("data"),
        }
    }
}

/// Artifact storage and rate-limiting thresholds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ShareLimitsConfig {
    pub max_artifact_bytes: u64,
    pub max_files_per_artifact: u32,
    pub max_total_bytes: u64,
    /// `Some(0)` = overwrite only, `Some(n)` = keep newest `n`, `None` = unlimited.
    pub max_versions_per_artifact: Option<u32>,
    pub allow_never_expire: bool,
    pub unlock_attempts_per_minute: u32,
}

impl Default for ShareLimitsConfig {
    fn default() -> Self {
        Self {
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            max_files_per_artifact: DEFAULT_MAX_FILES_PER_ARTIFACT,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            max_versions_per_artifact: DEFAULT_MAX_VERSIONS_PER_ARTIFACT,
            allow_never_expire: true,
            unlock_attempts_per_minute: DEFAULT_UNLOCK_ATTEMPTS_PER_MINUTE,
        }
    }
}

impl ShareLimitsConfig {
    pub fn to_wire(&self) -> ShareHostLimits {
        ShareHostLimits {
            max_artifact_bytes: self.max_artifact_bytes,
            max_files_per_artifact: self.max_files_per_artifact,
            max_total_bytes: self.max_total_bytes,
            max_versions_per_artifact: self.max_versions_per_artifact,
            allow_never_expire: self.allow_never_expire,
        }
    }
}

/// Coordinator mirror configuration as loaded from `share.jsonc`.
///
/// Accepts `token` or `tokenFile` on each relay entry and resolves them into a
/// [`CoordinatorMirrorSpec`] at startup.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CoordinatorConfig {
    pub id: String,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub relays: Vec<RelayConfig>,
}

impl CoordinatorConfig {
    pub fn resolve(&self) -> anyhow::Result<CoordinatorMirrorSpec> {
        let relays = resolve_relays(&self.relays)?;
        Ok(CoordinatorMirrorSpec {
            id: self.id.clone(),
            addresses: self.addresses.clone(),
            relays,
        })
    }
}

/// Parsed `share.jsonc` configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ShareConfig {
    pub base_domain: String,
    pub http_listen: SocketAddr,
    pub listen: SocketAddr,
    /// Accepts `url`, optional `pin`, optional `quicPort`, and either `token` or `tokenFile`.
    pub relays: Vec<RelayConfig>,
    pub advertise_address: Option<String>,
    pub port_mapping: bool,
    pub identity_file: Option<PathBuf>,
    pub authorized_keys_file: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_ip_nets")]
    pub trusted_proxies: Vec<IpNet>,
    pub coordinator: Option<CoordinatorConfig>,
    pub limits: ShareLimitsConfig,
}

impl Default for ShareConfig {
    fn default() -> Self {
        Self {
            base_domain: String::new(),
            http_listen: SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_SHARE_HTTP_PORT)),
            listen: SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_SHARE_IROH_PORT)),
            relays: Vec::new(),
            advertise_address: None,
            port_mapping: false,
            identity_file: None,
            authorized_keys_file: None,
            trusted_proxies: default_trusted_proxies(),
            coordinator: None,
            limits: ShareLimitsConfig::default(),
        }
    }
}

fn default_trusted_proxies() -> Vec<IpNet> {
    vec![
        "127.0.0.1/8".parse().expect("valid loopback CIDR"),
        "::1/128".parse().expect("valid IPv6 loopback CIDR"),
    ]
}

fn deserialize_ip_nets<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<IpNet>, D::Error> {
    let raw = Vec::<String>::deserialize(deserializer)?;
    raw.into_iter()
        .map(|s| s.parse::<IpNet>().map_err(serde::de::Error::custom))
        .collect()
}

pub fn default_path(config_dir: &Path) -> PathBuf {
    config_dir.join(SHARE_CONFIG_FILE)
}

/// Load and validate `share.jsonc`. A missing or empty file returns defaults.
pub fn load(path: &Path) -> anyhow::Result<ShareConfig> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ShareConfig::default());
        }
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if raw.trim().is_empty() {
        return Ok(ShareConfig::default());
    }
    let value = jsonc_parser::parse_to_serde_value::<Value>(&raw, &Default::default())
        .map_err(|error| anyhow!("parse {}: {error}", path.display()))?;
    let config: ShareConfig = serde_json::from_value(value)
        .map_err(|error| anyhow!("invalid {}: {error}", path.display()))?;
    validate(&config)?;
    Ok(config)
}

pub fn validate(config: &ShareConfig) -> anyhow::Result<()> {
    if !config.base_domain.is_empty() {
        ensure!(
            valid_domain(&config.base_domain),
            "invalid baseDomain: {:?}",
            config.base_domain
        );
    }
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
            valid_address(address),
            "invalid advertiseAddress: expected host:port"
        );
    }
    if let Some(spec) = &config.coordinator {
        validate_coordinator_config(spec)?;
    }
    ensure!(
        config.limits.max_artifact_bytes > 0,
        "limits.maxArtifactBytes must be greater than 0"
    );
    ensure!(
        config.limits.max_files_per_artifact > 0,
        "limits.maxFilesPerArtifact must be greater than 0"
    );
    ensure!(
        config.limits.max_total_bytes > 0,
        "limits.maxTotalBytes must be greater than 0"
    );
    ensure!(
        config.limits.unlock_attempts_per_minute > 0,
        "limits.unlockAttemptsPerMinute must be greater than 0"
    );
    Ok(())
}

fn validate_coordinator_peer(id: &str, addresses: &[String]) -> anyhow::Result<()> {
    parse_id(id).map_err(|error| anyhow!("invalid coordinator.id: {error}"))?;
    for address in addresses {
        ensure!(
            valid_address(address),
            "invalid coordinator address {address:?}: expected host:port"
        );
    }
    Ok(())
}

pub fn validate_coordinator_config(spec: &CoordinatorConfig) -> anyhow::Result<()> {
    validate_coordinator_peer(&spec.id, &spec.addresses)?;
    validate_relays(&spec.relays)?;
    Ok(())
}

pub fn validate_coordinator_spec(spec: &CoordinatorMirrorSpec) -> anyhow::Result<()> {
    validate_coordinator_peer(&spec.id, &spec.addresses)?;
    let mut urls = HashSet::new();
    for relay in &spec.relays {
        let parsed = parse_relay(&relay.url, relay.pin.as_deref(), relay.quic_port)?;
        ensure!(
            urls.insert(parsed.url),
            "duplicate coordinator relay URL: {}",
            relay.url
        );
    }
    Ok(())
}

/// Load the provisioned `identityFile`, or generate one inside `config_dir`.
pub fn identity(config_dir: &Path, config: &ShareConfig) -> anyhow::Result<Identity> {
    Ok(match &config.identity_file {
        Some(path) => Identity::load(path)?,
        None => Identity::load_or_generate(config_dir, "share")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jsonc_and_rejects_invalid_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SHARE_CONFIG_FILE);
        assert!(load(&path).unwrap().base_domain.is_empty());

        fs::write(
            &path,
            r#"{
              // comments supported
              "baseDomain": "share.example.org",
              "limits": { "maxVersionsPerArtifact": null }
            }"#,
        )
        .unwrap();
        let cfg = load(&path).unwrap();
        assert_eq!(cfg.base_domain, "share.example.org");
        assert_eq!(cfg.limits.max_versions_per_artifact, None);
        assert_eq!(cfg.http_listen, "127.0.0.1:7425".parse().unwrap());
        assert_eq!(cfg.listen, "0.0.0.0:7424".parse().unwrap());
        assert_eq!(cfg.trusted_proxies.len(), 2);

        fs::write(&path, r#"{ "identityFile": "share.pem" }"#).unwrap();
        assert!(load(&path).unwrap_err().to_string().contains("absolute"));

        fs::write(&path, r#"{ "unknown": true }"#).unwrap();
        assert!(load(&path)
            .unwrap_err()
            .to_string()
            .contains("unknown field"));

        fs::write(&path, r#"{ "baseDomain": "-bad.example" }"#).unwrap();
        assert!(load(&path).unwrap_err().to_string().contains("baseDomain"));
    }

    #[test]
    fn coordinator_config_resolves_token_file() {
        let dir = tempfile::tempdir().unwrap();
        let token_path = dir.path().join("relay.token");
        fs::write(&token_path, "  coord-secret\n").unwrap();
        let coord_id = axome_client::Identity::create(&dir.path().join("coord.pem"))
            .unwrap()
            .id()
            .to_string();

        let cfg_path = dir.path().join(SHARE_CONFIG_FILE);
        fs::write(
            &cfg_path,
            serde_json::json!({
                "baseDomain": "share.example.org",
                "coordinator": {
                    "id": coord_id,
                    "addresses": ["127.0.0.1:7420"],
                    "relays": [{
                        "url": "https://relay.example.org",
                        "tokenFile": token_path
                    }]
                }
            })
            .to_string(),
        )
        .unwrap();
        let cfg = load(&cfg_path).unwrap();
        let resolved = cfg.coordinator.unwrap().resolve().unwrap();
        assert_eq!(resolved.relays[0].token.as_deref(), Some("coord-secret"));
    }
}
