use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const APP_DIR: &str = "axome";
pub const SETTINGS_FILE: &str = "settings.jsonc";
const SHORTCUTS_FILE: &str = "shortcuts.jsonc";
const MODELS_FILE: &str = "models.jsonc";
const THEME_FILE: &str = "theme.jsonc";
const BACKGROUNDS_DIR: &str = "backgrounds";

/// File the running service publishes so same-user clients can find it.
pub const SERVICE_ENDPOINT_FILE: &str = "service.json";
/// Held with an exclusive advisory lock for the service's whole life.
pub const SERVICE_LOCK_FILE: &str = "service.lock";
/// Identity the service provisions for same-user clients.
pub const LOCAL_CLIENT_STEM: &str = "local-client";
pub const SERVICE_UNIT: &str = "axome-server.service";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceEndpoint {
    pub pid: u32,
    /// The ALPN string the service speaks, e.g. "axome/2".
    pub protocol: String,
    /// Loopback address clients dial: `127.0.0.1:<bound port>`.
    pub address: String,
    /// The service's machine id.
    pub id: String,
    /// True when this process is the main process of a per-user systemd unit,
    /// so `systemctl --user` can restart it.
    pub managed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostDirs {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl HostDirs {
    /// `$XDG_{CONFIG,DATA,CACHE}_HOME/axome`, falling back to the home directory.
    pub fn from_env() -> Result<Self, String> {
        Ok(Self {
            config: xdg_dir("XDG_CONFIG_HOME", ".config", APP_DIR)?,
            data: xdg_dir("XDG_DATA_HOME", ".local/share", APP_DIR)?,
            cache: xdg_dir("XDG_CACHE_HOME", ".cache", APP_DIR)?,
        })
    }

    /// Isolated `root/{config,data,cache}` directories for tests.
    pub fn under(root: &Path) -> Self {
        Self {
            config: root.join("config"),
            data: root.join("data"),
            cache: root.join("cache"),
        }
    }

    /// Scratch space for chat archives in flight. The service empties it at start.
    pub fn transfer(&self) -> PathBuf {
        self.cache.join("transfer")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.config.join(SETTINGS_FILE)
    }

    pub fn models_path(&self) -> PathBuf {
        self.config.join(MODELS_FILE)
    }

    pub fn shortcuts_path(&self) -> PathBuf {
        self.config.join(SHORTCUTS_FILE)
    }

    pub fn theme_path(&self) -> PathBuf {
        self.config.join(THEME_FILE)
    }

    pub fn backgrounds_dir(&self) -> PathBuf {
        self.config.join(BACKGROUNDS_DIR)
    }

    /// Downloaded model files, shared by memory and predictive text.
    pub fn local_models_dir(&self) -> PathBuf {
        self.data.join("models")
    }

    pub fn service_endpoint_path(&self) -> PathBuf {
        self.data.join(SERVICE_ENDPOINT_FILE)
    }

    pub fn service_lock_path(&self) -> PathBuf {
        self.data.join(SERVICE_LOCK_FILE)
    }

    pub fn local_client_identity_path(&self) -> PathBuf {
        self.data.join(format!("{LOCAL_CLIENT_STEM}.pem"))
    }
}

/// Resolve `$<env_key>/<app>`, falling back to `$HOME/<home_fallback>/<app>`.
///
/// Treats empty env vars (including `HOME=""`) as unset.
pub fn xdg_dir(env_key: &str, home_fallback: &str, app: &str) -> Result<PathBuf, String> {
    let xdg = std::env::var_os(env_key);
    let home = std::env::var_os("HOME");
    directory(xdg.as_deref(), home.as_deref(), home_fallback, app)
}

fn directory(
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
    fallback: &str,
    app: &str,
) -> Result<PathBuf, String> {
    let base = match xdg.filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(
            home.filter(|value| !value.is_empty())
                .ok_or_else(|| format!("HOME is required to resolve {fallback} path"))?,
        )
        .join(fallback),
    };
    Ok(base.join(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_preserve_xdg_and_home_resolution() {
        for fallback in [".config", ".local/share", ".cache"] {
            assert_eq!(
                directory(Some(OsStr::new("/tmp/xdg")), None, fallback, APP_DIR).unwrap(),
                PathBuf::from("/tmp/xdg/axome")
            );
            assert_eq!(
                directory(Some(OsStr::new("relative")), None, fallback, "axome-share").unwrap(),
                PathBuf::from("relative/axome-share")
            );
            for xdg in [None, Some(OsStr::new(""))] {
                assert_eq!(
                    directory(xdg, Some(OsStr::new("/home/test")), fallback, APP_DIR).unwrap(),
                    Path::new("/home/test").join(fallback).join("axome")
                );
                assert!(directory(xdg, None, fallback, APP_DIR).is_err());
                assert!(directory(xdg, Some(OsStr::new("")), fallback, APP_DIR).is_err());
            }
        }
    }

    #[test]
    fn settings_and_shortcuts_share_config_directory() {
        let dirs = HostDirs::under(Path::new("/tmp/host"));
        assert_eq!(
            dirs.models_path(),
            PathBuf::from("/tmp/host/config/models.jsonc")
        );
        assert_eq!(
            dirs.settings_path(),
            PathBuf::from("/tmp/host/config/settings.jsonc")
        );
        assert_eq!(
            dirs.shortcuts_path(),
            PathBuf::from("/tmp/host/config/shortcuts.jsonc")
        );
        assert_eq!(
            dirs.theme_path(),
            PathBuf::from("/tmp/host/config/theme.jsonc")
        );
        assert_eq!(
            dirs.backgrounds_dir(),
            PathBuf::from("/tmp/host/config/backgrounds")
        );
    }
}
