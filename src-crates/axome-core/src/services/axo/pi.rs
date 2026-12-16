//! The pi bridge: owns the running `axo_pi::Pi`, if any, and keeps it in line with the
//! global `axo.pi` settings.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axo_ai::Models;
use axome_protocol::axo::{AxoPiState, AxoPiStatus};
use axome_protocol::axo_settings::{AxoPiCredentials, AxoPiSettings};

use super::env;
use super::extensions::ProviderExtensionOrigin;
use crate::{errors::ApiError, HostDirs};

/// The `via` of every provider the bridge publishes.
pub(super) const VIA: &str = "pi";

const NO_BUN: &str = "Bun was not found; pi needs it to run";

pub(crate) struct PiBridge {
    /// Serializes start/stop so two settings changes never race.
    applying: tokio::sync::Mutex<()>,
    state: parking_lot::Mutex<PiState>,
}

struct PiState {
    closed: bool,
    settings: AxoPiSettings,
    pi: Option<axo_pi::Pi>,
    /// Why pi is not running though enabled: Bun missing, or `Pi::start` failed.
    error: Option<String>,
}

/// What the bridge publishes now: its account ids and its status, read together.
pub(super) struct PiSnapshot {
    pub accounts: HashSet<String>,
    pub status: AxoPiStatus,
}

/// `Some("pi")` for a provider the bridge publishes, unless an extension claims the same id.
pub(super) fn via(
    id: &str,
    accounts: &HashSet<String>,
    origins: &HashMap<String, ProviderExtensionOrigin>,
) -> Option<String> {
    (accounts.contains(id) && !origins.contains_key(id)).then(|| VIA.to_owned())
}

impl PiBridge {
    /// An idle bridge with no `Pi`; `apply` starts it.
    pub(crate) fn new(settings: AxoPiSettings) -> Self {
        Self {
            applying: tokio::sync::Mutex::new(()),
            state: parking_lot::Mutex::new(PiState {
                closed: false,
                settings,
                pi: None,
                error: None,
            }),
        }
    }

    /// Brings the bridge in line with `settings`, the global `axo.pi` of the caller's settings
    /// snapshot; `true` when it restarted or stopped.
    pub(super) async fn apply(
        &self,
        models: &Models,
        supervisor: Arc<axo::ProcessSupervisor>,
        dirs: &HostDirs,
        settings: AxoPiSettings,
        bun: Option<&Path>,
    ) -> bool {
        self.apply_with(models, supervisor, dirs, settings, || env::bun_path(bun).0)
            .await
    }

    async fn apply_with(
        &self,
        models: &Models,
        supervisor: Arc<axo::ProcessSupervisor>,
        dirs: &HostDirs,
        settings: AxoPiSettings,
        resolve_bun: impl FnOnce() -> Option<PathBuf>,
    ) -> bool {
        let _applying = self.applying.lock().await;
        if self.state.lock().closed {
            return false;
        }
        let old = {
            let mut state = self.state.lock();
            if state.settings == settings && state.pi.is_some() == settings.enabled {
                return false;
            }
            state.pi.take()
        };
        if let Some(old) = old {
            old.shutdown().await;
        }
        let (pi, error) = if settings.enabled {
            match start(models, supervisor, dirs, settings, resolve_bun()) {
                Ok(pi) => (Some(pi), None),
                Err(error) => {
                    tracing::warn!(%error, "pi bridge is unavailable");
                    (None, Some(error))
                }
            }
        } else {
            (None, None)
        };
        let mut state = self.state.lock();
        state.settings = settings;
        state.pi = pi;
        state.error = error;
        true
    }

    /// The published accounts and status, from one read of the bridge.
    pub(super) fn snapshot(&self) -> PiSnapshot {
        let (settings, pi, error) = {
            let state = self.state.lock();
            (state.settings, state.pi.clone(), state.error.clone())
        };
        let accounts = pi
            .as_ref()
            .map(|pi| {
                pi.accounts()
                    .into_iter()
                    .map(|account| account.provider)
                    .collect()
            })
            .unwrap_or_default();
        PiSnapshot {
            accounts,
            status: status(settings, pi.as_ref().map(axo_pi::Pi::status), error),
        }
    }

    /// Rereads pi's files and catalogs (and retries a failed helper); success when off.
    pub(super) async fn refresh(&self) -> Result<(), String> {
        let (enabled, pi, error) = {
            let state = self.state.lock();
            (
                state.settings.enabled,
                state.pi.clone(),
                state.error.clone(),
            )
        };
        if !enabled {
            return Ok(());
        }
        match pi {
            Some(pi) => pi.refresh().await.map_err(|error| error.to_string()),
            None => Err(error.unwrap_or_else(|| "pi is not running".into())),
        }
    }

    /// The running `Pi`, for sign-in; clones share its helper.
    pub(super) fn instance(&self) -> Result<axo_pi::Pi, ApiError> {
        let state = self.state.lock();
        if !state.settings.enabled {
            return Err(ApiError::InvalidArgument("pi is turned off".into()));
        }
        state.pi.clone().ok_or_else(|| {
            ApiError::Internal(
                state
                    .error
                    .clone()
                    .unwrap_or_else(|| "pi is not running".into()),
            )
        })
    }

    /// Stops pi for good: no later `apply` starts it again.
    pub(super) async fn shutdown(&self) {
        let _applying = self.applying.lock().await;
        let pi = {
            let mut state = self.state.lock();
            state.closed = true;
            state.pi.take()
        };
        if let Some(pi) = pi {
            pi.shutdown().await;
        }
    }
}

fn start(
    models: &Models,
    supervisor: Arc<axo::ProcessSupervisor>,
    dirs: &HostDirs,
    settings: AxoPiSettings,
    bun: Option<PathBuf>,
) -> Result<axo_pi::Pi, String> {
    let bun = bun.ok_or_else(|| NO_BUN.to_owned())?;
    let env = env::helper_env(Some(&bun));
    let (credentials, mode) = match settings.credentials {
        AxoPiCredentials::Shared => (axo_pi::Credentials::Shared, "shared"),
        AxoPiCredentials::Separate => (axo_pi::Credentials::Separate, "separate"),
    };
    axo_pi::Pi::start(
        models,
        supervisor,
        axo_pi::Options {
            bun,
            // One directory per mode, so one mode's accounts cache never publishes as the other's.
            dir: dirs.data.join("axo/pi").join(mode),
            env,
            credentials,
            ambient: false,
        },
    )
    .map_err(|error| format!("pi could not start: {error}"))
}

fn status(
    settings: AxoPiSettings,
    pi: Option<axo_pi::Status>,
    error: Option<String>,
) -> AxoPiStatus {
    let (state, error) = match (&pi, error) {
        _ if !settings.enabled => (AxoPiState::Off, None),
        (Some(status), _) => match &status.helper {
            axo_pi::HelperState::Starting => (AxoPiState::Starting, None),
            axo_pi::HelperState::Running => (AxoPiState::Running, None),
            axo_pi::HelperState::Failed(message) => (AxoPiState::Failed, Some(message.clone())),
            axo_pi::HelperState::Stopped => (AxoPiState::Off, None),
        },
        (None, Some(error)) => (AxoPiState::Failed, Some(error)),
        (None, None) => (AxoPiState::Off, None),
    };
    AxoPiStatus {
        enabled: settings.enabled,
        credentials: settings.credentials,
        state,
        set_up: pi.is_some_and(|status| status.set_up),
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> ProviderExtensionOrigin {
        ProviderExtensionOrigin {
            id: "lab/ext".into(),
            project: false,
            hides: None,
        }
    }

    #[test]
    fn via_names_only_bridge_accounts_no_extension_claims() {
        let accounts = HashSet::from(["pi-openai-codex".to_owned(), "pi-claimed".to_owned()]);
        let origins = HashMap::from([("pi-claimed".to_owned(), origin())]);
        assert_eq!(
            via("pi-openai-codex", &accounts, &origins).as_deref(),
            Some(VIA)
        );
        // A prefix alone is not membership.
        assert_eq!(via("pi-unlisted", &accounts, &origins), None);
        assert_eq!(via("openai", &accounts, &origins), None);
        // An extension claiming the same id suppresses the attribution.
        assert_eq!(via("pi-claimed", &accounts, &origins), None);
    }

    fn write_settings(dirs: &HostDirs, axo: serde_json::Value) {
        std::fs::create_dir_all(&dirs.config).unwrap();
        std::fs::write(
            dirs.settings_path(),
            serde_json::json!({ "axo": axo }).to_string(),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn missing_bun_fails_and_disabling_turns_off() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = HostDirs::under(dir.path());
        let models = Models::load(axo_ai::ModelsOptions {
            cache_dir: None,
            config: Default::default(),
            extended_context: false,
            credentials: Arc::new(axo_ai::FileCredentialStore::new(
                dir.path().join("auth.json"),
            )),
            http_client: None,
            websocket_client: None,
        })
        .await
        .unwrap();
        let supervisor = axo::ProcessSupervisor::new(axo::Supervision::ProcessGroup);
        let bridge = PiBridge::new(AxoPiSettings {
            enabled: false,
            ..Default::default()
        });

        // No file: the defaults, on and shared.
        let read = |dirs: &HostDirs| {
            super::super::config::HostSettings::load(dirs)
                .unwrap()
                .pi
                .unwrap()
        };
        assert_eq!(read(&dirs), AxoPiSettings::default());
        assert!(
            bridge
                .apply_with(&models, supervisor.clone(), &dirs, read(&dirs), || None)
                .await
        );
        let snapshot = bridge.snapshot();
        assert!(snapshot.accounts.is_empty());
        assert_eq!(
            snapshot.status,
            AxoPiStatus {
                enabled: true,
                credentials: AxoPiCredentials::Shared,
                state: AxoPiState::Failed,
                set_up: false,
                error: Some(NO_BUN.into()),
            }
        );
        assert_eq!(bridge.refresh().await.unwrap_err(), NO_BUN);
        assert!(bridge.instance().is_err());

        write_settings(
            &dirs,
            serde_json::json!({ "pi": { "enabled": false, "credentials": "separate" } }),
        );
        assert!(
            bridge
                .apply_with(&models, supervisor.clone(), &dirs, read(&dirs), || None)
                .await
        );
        let status = bridge.snapshot().status;
        assert_eq!(status.state, AxoPiState::Off);
        assert_eq!(status.credentials, AxoPiCredentials::Separate);
        assert_eq!(status.error, None);
        assert!(bridge.refresh().await.is_ok());
        assert!(matches!(
            bridge.instance(),
            Err(ApiError::InvalidArgument(_))
        ));
        // Unchanged settings are a no-op.
        assert!(
            !bridge
                .apply_with(&models, supervisor.clone(), &dirs, read(&dirs), || None)
                .await
        );

        // Closed for good: nothing restarts it.
        write_settings(&dirs, serde_json::json!({ "pi": { "enabled": true } }));
        bridge.shutdown().await;
        assert!(
            !bridge
                .apply_with(&models, supervisor, &dirs, read(&dirs), || None)
                .await
        );
        assert_eq!(bridge.snapshot().status.state, AxoPiState::Off);
    }
}
