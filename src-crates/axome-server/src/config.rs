use anyhow::{anyhow, bail, ensure, Context};
use axome_client::Identity;
use axome_core::{errors::ApiError, services::settings::patch_jsonc_key};
use axome_protocol::server_config::{
    ServerConfig, ServerConfigView, WebConfig, SERVER_CONFIG_FILE,
};
use serde_json::Value;
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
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
    Ok(config)
}

pub(crate) struct RunningConfig {
    pub machine_id: String,
    pub path: PathBuf,
    pub bound: SocketAddr,
    pub coordinator: bool,
    pub advertise_address: Option<String>,
    pub listen: Option<SocketAddr>,
}

pub(crate) fn machine_name() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| fs::read_to_string("/etc/hostname"))
        .map(|name| name.trim().to_owned())
        .unwrap_or_else(|_| "localhost".into())
}

impl RunningConfig {
    pub fn view(&self) -> Result<ServerConfigView, ApiError> {
        let config = load(&self.path)?;
        let listen = self.listen.unwrap_or(config.listen);
        Ok(ServerConfigView {
            machine_id: self.machine_id.clone(),
            machine_name: machine_name(),
            coordinator: self.coordinator,
            listen: listen.to_string(),
            network: !listen.ip().to_canonical().is_loopback(),
            config_path: self.path.to_string_lossy().into_owned(),
            writable: writable(&self.path),
            listen_overridden: self.listen.is_some(),
            restart_required: listen != self.bound || self.coordinator != config.coordinator,
        })
    }

    pub fn set_network(&self, enabled: bool) -> Result<ServerConfigView, ApiError> {
        if self.listen.is_some() {
            return Err(ApiError::InvalidArgument(
                "Listen address is set by --listen".into(),
            ));
        }
        let config = load(&self.path)?;
        if !enabled && config.coordinator {
            return Err(ApiError::InvalidArgument(
                "Turn off the coordinator first".into(),
            ));
        }
        self.patch(
            "listen",
            enabled.then(|| Value::String(format!("0.0.0.0:{}", config.listen.port()))),
        )
    }

    pub fn set_coordinator(&self, enabled: bool) -> Result<ServerConfigView, ApiError> {
        if enabled && !self.view()?.network {
            return Err(ApiError::InvalidArgument(
                r#"Turn on "Allow other machines to connect" first"#.into(),
            ));
        }
        self.patch("coordinator", enabled.then_some(Value::Bool(true)))
    }

    fn patch(&self, key: &str, value: Option<Value>) -> Result<ServerConfigView, ApiError> {
        if !writable(&self.path) {
            return Err(ApiError::InvalidArgument(format!(
                "Read-only config file: {}",
                self.path.display()
            )));
        }
        patch_jsonc_key(&self.path, key, value)?;
        self.view()
    }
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

/// The daemon's TLS identity: the provisioned `identityFile`, else one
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
