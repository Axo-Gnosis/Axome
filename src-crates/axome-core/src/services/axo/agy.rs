//! The Antigravity (`agy acp`) bridge: owns the running `axo_agy::Agy`, if any, keeps it in
//! line with the global `axo.agy` settings, and registers its driver while enabled.

use std::path::PathBuf;
use std::sync::Arc;

use axome_protocol::axo::{AxoAgyBinarySource, AxoAgyState, AxoAgyStatus};
use axome_protocol::axo_settings::{AxoAgyBinaryPolicy, AxoAgyCredentials, AxoAgySettings};
use tokio::sync::watch;

use super::env;
use crate::{errors::ApiError, HostDirs};

/// The packaged `axo-agy-hook`; unset, axo-agy looks beside the executable, then on `PATH`.
const HOOK_ENV: &str = "AXOME_AGY_HOOK";

pub(crate) struct AgyBridge {
    /// Serializes apply and shutdown so two settings changes never race.
    applying: tokio::sync::Mutex<()>,
    http: reqwest::Client,
    state: parking_lot::Mutex<AgyState>,
    /// Bumped whenever `status()` may read differently: a restart, a stop, or a binary change.
    changes: Arc<watch::Sender<u64>>,
}

struct AgyState {
    closed: bool,
    settings: AxoAgySettings,
    agy: Option<axo_agy::Agy>,
    /// Ensures the binary and forwards its state changes; aborting it cancels a download.
    task: Option<tokio::task::AbortHandle>,
    /// Why `Agy::new` failed though enabled.
    error: Option<String>,
}

impl AgyBridge {
    /// An idle bridge with no `Agy`; `apply` starts it.
    pub(crate) fn new(settings: AxoAgySettings) -> Self {
        Self {
            applying: tokio::sync::Mutex::new(()),
            http: reqwest::Client::new(),
            state: parking_lot::Mutex::new(AgyState {
                closed: false,
                settings,
                agy: None,
                task: None,
                error: None,
            }),
            changes: Arc::new(watch::channel(0).0),
        }
    }

    /// Brings the bridge in line with `settings`, the global `axo.agy` of the caller's settings
    /// snapshot; `true` when it restarted or stopped.
    pub(super) async fn apply(
        &self,
        axo: &axo::Axo,
        dirs: &HostDirs,
        settings: AxoAgySettings,
    ) -> bool {
        self.apply_with(axo, settings, || options(dirs, settings))
            .await
    }

    async fn apply_with(
        &self,
        axo: &axo::Axo,
        settings: AxoAgySettings,
        options: impl FnOnce() -> axo_agy::AgyOptions,
    ) -> bool {
        let _applying = self.applying.lock().await;
        let old = {
            let mut state = self.state.lock();
            if state.closed
                || (state.settings == settings && state.agy.is_some() == settings.enabled)
            {
                return false;
            }
            if let Some(task) = state.task.take() {
                task.abort();
            }
            state.agy.take()
        };
        axo.drivers().unregister(axo_agy::DRIVER_ID);
        // A cancelled download may leave this `Agy` publishing `Downloading`; it is discarded.
        if let Some(old) = old {
            old.shutdown().await;
        }
        let (agy, task, error) = if settings.enabled {
            match self.start(axo, options()) {
                Ok((agy, task)) => (Some(agy), Some(task), None),
                Err(error) => {
                    tracing::warn!(%error, "agy bridge is unavailable");
                    (None, None, Some(error))
                }
            }
        } else {
            (None, None, None)
        };
        {
            let mut state = self.state.lock();
            state.settings = settings;
            state.agy = agy;
            state.task = task;
            state.error = error;
        }
        self.changes.send_modify(|rev| *rev += 1);
        true
    }

    /// Builds the `Agy`, registers its driver at once, and starts ensuring its binary.
    fn start(
        &self,
        axo: &axo::Axo,
        opts: axo_agy::AgyOptions,
    ) -> Result<(axo_agy::Agy, tokio::task::AbortHandle), String> {
        let agy = axo_agy::Agy::new(axo.supervisor(), self.http.clone(), opts)
            .map_err(|error| format!("agy could not start: {error}"))?;
        axo.drivers()
            .register(agy.driver_factory())
            .map_err(|error| format!("agy driver registration failed: {error}"))?;
        let task = {
            let agy = agy.clone();
            let drivers = Arc::clone(axo.drivers());
            let changes = Arc::clone(&self.changes);
            tokio::spawn(async move {
                let mut binary = agy.subscribe_binary();
                let mut last = std::mem::discriminant(&*binary.borrow());
                let ensure = agy.ensure_binary();
                tokio::pin!(ensure);
                let mut ensuring = true;
                loop {
                    tokio::select! {
                        result = &mut ensure, if ensuring => {
                            ensuring = false;
                            if let Err(error) = result {
                                tracing::warn!(%error, "agy binary is unavailable");
                            }
                        }
                        changed = binary.changed() => {
                            if changed.is_err() {
                                break;
                            }
                            // Download progress is not in the status; only a new state is.
                            let ready = matches!(*binary.borrow_and_update(), axo_agy::BinaryState::Ready(_));
                            let now = std::mem::discriminant(&*binary.borrow());
                            if now != last || ready {
                                last = now;
                                changes.send_modify(|rev| *rev += 1);
                            }
                            if ready {
                                let drivers = Arc::clone(&drivers);
                                tokio::spawn(async move {
                                    if let Err(error) = drivers.refresh_models(axo_agy::DRIVER_ID).await {
                                        tracing::debug!(%error, "agy model refresh skipped");
                                    }
                                });
                            }
                        }
                    }
                }
            })
            .abort_handle()
        };
        Ok((agy, task))
    }

    /// Changes whenever `status()` may read differently.
    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub(super) fn status(&self) -> AxoAgyStatus {
        let (settings, agy, error) = {
            let state = self.state.lock();
            (state.settings, state.agy.clone(), state.error.clone())
        };
        let mut status = AxoAgyStatus {
            enabled: settings.enabled,
            binary: settings.binary,
            credentials: settings.credentials,
            state: AxoAgyState::Off,
            version: None,
            source: None,
            path: None,
            error,
        };
        let Some(agy) = agy else {
            if status.error.is_some() {
                status.state = AxoAgyState::Failed;
            }
            return status;
        };
        match agy.binary_state() {
            axo_agy::BinaryState::Missing
            | axo_agy::BinaryState::Checking
            | axo_agy::BinaryState::Downloading { .. }
            | axo_agy::BinaryState::Extracting => status.state = AxoAgyState::Installing,
            axo_agy::BinaryState::Ready(resolved) => {
                status.state = AxoAgyState::Ready;
                status.version = resolved.version;
                status.source = Some(match resolved.source {
                    axo_agy::BinarySource::System => AxoAgyBinarySource::System,
                    axo_agy::BinarySource::Managed => AxoAgyBinarySource::Managed,
                });
                status.path = Some(resolved.path.display().to_string());
                // Search and completion still work; chats cannot start.
                status.error = agy
                    .hook_status()
                    .err()
                    .map(|error| format!("agy chats cannot start: {error}"));
            }
            axo_agy::BinaryState::Failed(error) => {
                status.state = AxoAgyState::Failed;
                status.error = Some(error);
            }
        }
        status
    }

    /// The running `Agy`, if enabled and started; clones share its runtime.
    pub(super) fn instance(&self) -> Option<axo_agy::Agy> {
        self.state.lock().agy.clone()
    }

    /// Installs or updates the managed `agy` binary; the binary watch publishes the result.
    pub(super) async fn update(&self) -> Result<AxoAgyStatus, ApiError> {
        let agy = self
            .instance()
            .ok_or_else(|| ApiError::InvalidArgument("agy is turned off".into()))?;
        agy.update_managed()
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        Ok(self.status())
    }

    /// Stops `agy` for good: no later `apply` starts it again.
    pub(super) async fn shutdown(&self, axo: &axo::Axo) {
        let _applying = self.applying.lock().await;
        let agy = {
            let mut state = self.state.lock();
            state.closed = true;
            if let Some(task) = state.task.take() {
                task.abort();
            }
            state.agy.take()
        };
        axo.drivers().unregister(axo_agy::DRIVER_ID);
        if let Some(agy) = agy {
            agy.shutdown().await;
        }
    }
}

fn options(dirs: &HostDirs, settings: AxoAgySettings) -> axo_agy::AgyOptions {
    let data_dir = dirs.data.join("axo/agy");
    let managed_dir = data_dir.join("bin");
    let mut opts = axo_agy::AgyOptions::new(data_dir);
    opts.binary = match settings.binary {
        AxoAgyBinaryPolicy::Auto => axo_agy::BinaryPolicy::Auto { managed_dir },
        AxoAgyBinaryPolicy::SystemOnly => axo_agy::BinaryPolicy::PathOnly,
        AxoAgyBinaryPolicy::ManagedOnly => axo_agy::BinaryPolicy::Managed(managed_dir),
    };
    opts.credentials = match settings.credentials {
        AxoAgyCredentials::Shared => axo_agy::Credentials::Shared,
        AxoAgyCredentials::Separate => axo_agy::Credentials::Separate,
    };
    opts.hook_binary = std::env::var_os(HOOK_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    opts.env = env::helper_env(None);
    opts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Duration;

    async fn test_axo(dir: &Path) -> Arc<axo::Axo> {
        let models = axo_ai::Models::load(axo_ai::ModelsOptions {
            cache_dir: None,
            config: Default::default(),
            extended_context: false,
            credentials: Arc::new(axo_ai::FileCredentialStore::new(dir.join("auth.json"))),
            http_client: None,
            websocket_client: None,
        })
        .await
        .unwrap();
        let store = Arc::new(axo::JsonlStore::new(dir.join("sessions")));
        Arc::new(axo::Axo::builder(Arc::new(models), store).build())
    }

    /// Options rooted in `dir` whose `PATH` holds no `agy`.
    fn isolated(dir: &Path, binary: axo_agy::BinaryPolicy) -> axo_agy::AgyOptions {
        let mut opts = axo_agy::AgyOptions::new(dir.join("agy"));
        opts.binary = binary;
        opts.env = [("PATH".into(), dir.join("empty-path").into_os_string())].into();
        opts
    }

    fn registered(axo: &axo::Axo) -> bool {
        axo.drivers().get(axo_agy::DRIVER_ID).is_some()
    }

    async fn wait_for(bridge: &AgyBridge, state: AxoAgyState) {
        let mut changes = bridge.subscribe();
        tokio::time::timeout(Duration::from_secs(10), async {
            while bridge.status().state != state {
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap_or_else(|_| panic!("agy never reached {state:?}: {:?}", bridge.status()));
    }

    #[tokio::test]
    async fn lifecycle_follows_settings() {
        let dir = tempfile::tempdir().unwrap();
        let axo = test_axo(dir.path()).await;
        let enabled = |binary| AxoAgySettings {
            enabled: true,
            binary,
            credentials: AxoAgyCredentials::Shared,
        };

        // Disabled: Off, no driver; matching settings are a no-op.
        let bridge = AgyBridge::new(AxoAgySettings::default());
        assert_eq!(bridge.status().state, AxoAgyState::Off);
        assert!(
            !bridge
                .apply_with(&axo, AxoAgySettings::default(), || unreachable!())
                .await
        );
        assert!(!registered(&axo));

        // Enabled with no binary under a policy that never downloads: Failed, driver kept (D5).
        let path_only = enabled(AxoAgyBinaryPolicy::SystemOnly);
        assert!(
            bridge
                .apply_with(&axo, path_only, || {
                    isolated(dir.path(), axo_agy::BinaryPolicy::PathOnly)
                })
                .await
        );
        assert!(registered(&axo));
        assert_eq!(bridge.status().credentials, AxoAgyCredentials::Shared);
        wait_for(&bridge, AxoAgyState::Failed).await;

        // Switching credentials restarts the bridge and updates status.
        let separate = AxoAgySettings {
            credentials: AxoAgyCredentials::Separate,
            ..path_only
        };
        assert!(
            bridge
                .apply_with(&axo, separate, || {
                    let mut opts = isolated(dir.path(), axo_agy::BinaryPolicy::PathOnly);
                    opts.credentials = axo_agy::Credentials::Separate;
                    opts
                })
                .await
        );
        assert_eq!(bridge.status().credentials, AxoAgyCredentials::Separate);
        wait_for(&bridge, AxoAgyState::Failed).await;

        // Enable then disable during an install: Off, driver unregistered, download cancelled.
        let registry = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let registry_url = format!("http://{}/registry.json", registry.local_addr().unwrap());
        let managed = enabled(AxoAgyBinaryPolicy::ManagedOnly);
        assert!(
            bridge
                .apply_with(&axo, managed, || {
                    let mut opts = isolated(
                        dir.path(),
                        axo_agy::BinaryPolicy::Managed(dir.path().join("managed")),
                    );
                    opts.registry_url = registry_url;
                    opts
                })
                .await
        );
        // The registry accepts the request and never answers.
        let (_request, _) = registry.accept().await.unwrap();
        assert_eq!(bridge.status().state, AxoAgyState::Installing);
        let install = bridge.state.lock().task.clone().unwrap();
        assert!(
            bridge
                .apply_with(&axo, AxoAgySettings::default(), || unreachable!())
                .await
        );
        assert_eq!(bridge.status().state, AxoAgyState::Off);
        assert!(bridge.instance().is_none());
        assert!(!registered(&axo));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !install.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the install task was cancelled");

        // Shutdown blocks later applies.
        bridge.shutdown(&axo).await;
        assert!(!bridge.apply_with(&axo, path_only, || unreachable!()).await);
        assert_eq!(bridge.status().state, AxoAgyState::Off);
        assert!(!registered(&axo));
    }
}
