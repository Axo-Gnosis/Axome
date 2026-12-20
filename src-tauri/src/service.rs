use crate::EventSink;
use axome_client::{
    local::{self, LocalServiceError},
    RemoteClient,
};
use axome_protocol::{errors::ApiError, local::HostDirs};
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::Arc;

const STOPPED: &str = "Axome service is not running. Retry starts it.";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LocalServiceStatus {
    #[default]
    Starting,
    Connected,
    Reconnecting,
    Unavailable {
        message: String,
        can_start: bool,
    },
    Incompatible {
        service_protocol: String,
    },
}

/// Shared discovery and start policy, never a shared QUIC session.
pub struct LocalService {
    dirs: HostDirs,
    state: Mutex<State>,
    notify: EventSink<LocalServiceStatus>,
}

#[derive(Default)]
struct State {
    status: LocalServiceStatus,
    /// Connections handed out and not yet dropped, across all windows.
    live: usize,
}

/// Counts toward `Connected` until dropped, so a stale connection that ends
/// after a newer one connected cannot report the service as lost.
pub struct Live(Arc<LocalService>);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.update(|state| {
            state.live -= 1;
            if state.live == 0 && matches!(state.status, LocalServiceStatus::Connected) {
                state.status = LocalServiceStatus::Reconnecting;
            }
        });
    }
}

impl LocalService {
    pub fn new(dirs: HostDirs, notify: EventSink<LocalServiceStatus>) -> Self {
        Self {
            dirs,
            state: Mutex::default(),
            notify,
        }
    }

    pub fn status(&self) -> LocalServiceStatus {
        self.state.lock().status.clone()
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock();
        let before = state.status.clone();
        change(&mut state);
        if state.status != before {
            // Notify under the lock so windows see statuses in the order they were set.
            let _ = (self.notify)(state.status.clone());
        }
    }

    fn set(&self, status: LocalServiceStatus) {
        self.update(|state| state.status = status);
    }

    pub async fn restart(&self) -> Result<(), ApiError> {
        let dirs = self.dirs.clone();
        tokio::task::spawn_blocking(move || {
            let service = local::discover_running(&dirs)
                .map_err(|error| ApiError::Remote(error.to_string()))?;
            if !service.managed {
                return Err(ApiError::InvalidArgument(
                    "This service is not a user systemd unit; restart it where it was started"
                        .into(),
                ));
            }
            local::restart_unit().map_err(|error| ApiError::Remote(error.to_string()))
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))??;
        self.set(LocalServiceStatus::Starting);
        Ok(())
    }

    pub async fn stop(&self) -> Result<(), ApiError> {
        let remote = |e: LocalServiceError| ApiError::Remote(e.to_string());
        let service = local::discover(&self.dirs).map_err(remote)?;
        let client = local::connect(&self.dirs, &service).await.map_err(remote)?;
        let result = local::lifecycle("the quit request", client.service_quit()).await;
        client.close();
        result.map_err(|e| ApiError::Remote(e.to_string()))
    }

    /// Connect to the running service. Only `start` (the user asked for a
    /// connection) may start it; otherwise a stopped service stays stopped.
    pub async fn connect(self: &Arc<Self>, start: bool) -> Result<(RemoteClient, Live), ApiError> {
        match self.dial_local(start).await {
            Ok(client) => {
                self.update(|state| {
                    state.live += 1;
                    state.status = LocalServiceStatus::Connected;
                });
                Ok((client, Live(self.clone())))
            }
            Err(error) => {
                let status = match &error {
                    LocalServiceError::Incompatible { service_protocol } => {
                        LocalServiceStatus::Incompatible {
                            service_protocol: service_protocol.clone(),
                        }
                    }
                    LocalServiceError::NotRunning if !start => LocalServiceStatus::Unavailable {
                        message: STOPPED.into(),
                        can_start: true,
                    },
                    _ => LocalServiceStatus::Unavailable {
                        message: error.to_string(),
                        can_start: !matches!(
                            error,
                            LocalServiceError::NoUnit { .. } | LocalServiceError::NotRunning
                        ),
                    },
                };
                self.set(status);
                Err(ApiError::Remote(error.to_string()))
            }
        }
    }

    async fn dial_local(&self, start: bool) -> Result<RemoteClient, LocalServiceError> {
        let service = match local::discover(&self.dirs) {
            Err(LocalServiceError::NotRunning) if start => {
                self.set(LocalServiceStatus::Starting);
                local::start(&self.dirs).await?
            }
            result => result?,
        };
        let client = local::connect(&self.dirs, &service).await?;
        let vars = [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_CURRENT_DESKTOP",
            "XDG_SESSION_TYPE",
            "DBUS_SESSION_BUS_ADDRESS",
            "SSH_AUTH_SOCK",
            "XDG_RUNTIME_DIR",
        ]
        .into_iter()
        .filter_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| (name.to_owned(), value))
        })
        .collect();
        local::lifecycle("the connection check", client.environment_adopt(vars)).await?;
        Ok(client)
    }
}
