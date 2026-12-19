use crate::EventSink;
use axome_client::client::client_endpoint;
use axome_client::{
    local::{self, LocalServiceError},
    RemoteClient,
};
use axome_protocol::{errors::ApiError, local::HostDirs};
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::LazyLock;

const STOPPED: &str = "Axome service is stopped.";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LocalServiceStatus {
    #[default]
    Starting,
    Connected {
        version: String,
    },
    Reconnecting,
    Unavailable {
        message: String,
        can_start: bool,
    },
    Incompatible {
        service_version: String,
    },
}

/// Shared discovery and autostart policy, never a shared QUIC session.
pub struct LocalService {
    dirs: HostDirs,
    endpoint: LazyLock<quinn::Endpoint>,
    state: Mutex<State>,
    notify: EventSink<LocalServiceStatus>,
}

#[derive(Default)]
struct State {
    held: bool,
    status: LocalServiceStatus,
}

impl LocalService {
    pub fn new(dirs: HostDirs, notify: EventSink<LocalServiceStatus>) -> Self {
        Self {
            dirs,
            endpoint: LazyLock::new(client_endpoint),
            state: Mutex::default(),
            notify,
        }
    }

    pub fn status(&self) -> LocalServiceStatus {
        self.state.lock().status.clone()
    }

    fn update(&self, status: LocalServiceStatus, held: Option<bool>) {
        let mut state = self.state.lock();
        if let Some(held) = held {
            state.held = held;
        } else if state.held {
            return;
        }
        if state.status != status {
            state.status = status.clone();
            drop(state);
            let _ = (self.notify)(status);
        }
    }

    pub fn hold_autostart(&self) {
        self.update(
            LocalServiceStatus::Unavailable {
                message: STOPPED.into(),
                can_start: true,
            },
            Some(true),
        );
    }

    /// The document reopens its own pipe. Never keep a spare client for retries.
    pub fn retry(&self) {
        self.update(LocalServiceStatus::Starting, Some(false));
    }

    pub(crate) fn disconnected(&self) {
        self.update(LocalServiceStatus::Reconnecting, None);
    }

    pub async fn restart(&self) -> Result<(), ApiError> {
        let dirs = self.dirs.clone();
        tokio::task::spawn_blocking(move || {
            let service = local::discover_running(&dirs)
                .map_err(|error| ApiError::Remote(error.to_string()))?;
            if !service.managed {
                return Err(ApiError::InvalidArgument(
                    "This service was started by hand; restart it there".into(),
                ));
            }
            local::restart_unit().map_err(|error| ApiError::Remote(error.to_string()))
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))??;
        self.retry();
        Ok(())
    }

    pub async fn stop(&self) -> Result<(), ApiError> {
        self.hold_autostart();
        let result = self.quit().await;
        if result.is_err() {
            self.retry();
        }
        result
    }

    async fn quit(&self) -> Result<(), ApiError> {
        let remote = |e: LocalServiceError| ApiError::Remote(e.to_string());
        let service = local::discover(&self.dirs).map_err(remote)?;
        let client = local::connect(&self.endpoint, &self.dirs, &service)
            .await
            .map_err(remote)?;
        let result = client.service_quit().await;
        client.close();
        result.map_err(|e| ApiError::Remote(e.to_string()))
    }

    pub async fn connect(&self) -> Result<RemoteClient, ApiError> {
        if self.state.lock().held {
            return Err(ApiError::Remote(STOPPED.into()));
        }
        let set_status = |status| self.update(status, None);
        match self.dial_local().await {
            Ok((client, version)) => {
                set_status(LocalServiceStatus::Connected { version });
                Ok(client)
            }
            Err(error) => {
                let message = error.to_string();
                set_status(match error {
                    LocalServiceError::Incompatible {
                        service_version, ..
                    } => LocalServiceStatus::Incompatible { service_version },
                    _ => LocalServiceStatus::Unavailable {
                        message: message.clone(),
                        can_start: !matches!(
                            error,
                            LocalServiceError::NoUnit { .. } | LocalServiceError::NotRunning
                        ),
                    },
                });
                Err(ApiError::Remote(message))
            }
        }
    }

    async fn dial_local(&self) -> Result<(RemoteClient, String), LocalServiceError> {
        let service = local::ensure_running(&self.dirs).await?;
        let client = local::connect(&self.endpoint, &self.dirs, &service).await?;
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
        client.environment_adopt(vars).await?;
        Ok((client, service.version))
    }
}
