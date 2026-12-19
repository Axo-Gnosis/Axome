use crate::host_events::EventSink;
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LocalServiceStatus {
    Starting,
    Connected { version: String },
    Reconnecting,
    Unavailable { message: String, can_start: bool },
    Incompatible { service_version: String },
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
    status: Option<LocalServiceStatus>,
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

    pub fn status(&self) -> Option<LocalServiceStatus> {
        self.state.lock().status.clone()
    }

    fn update(&self, status: LocalServiceStatus, held: Option<bool>) {
        let mut state = self.state.lock();
        if let Some(held) = held {
            state.held = held;
        } else if state.held && status == LocalServiceStatus::Reconnecting {
            return;
        }
        if state.status.as_ref() != Some(&status) {
            state.status = Some(status.clone());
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

    pub async fn quit(&self) -> Result<(), ApiError> {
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
        let held = self.state.lock().held;
        let set_status = |status| self.update(status, None);
        match self.dial_local(held).await {
            Ok((client, version)) => {
                set_status(LocalServiceStatus::Connected { version });
                Ok(client)
            }
            Err(LocalServiceError::NotRunning) if held => {
                set_status(LocalServiceStatus::Unavailable {
                    message: STOPPED.into(),
                    can_start: true,
                });
                Err(ApiError::Remote(STOPPED.into()))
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

    async fn dial_local(&self, held: bool) -> Result<(RemoteClient, String), LocalServiceError> {
        let service = if held {
            local::discover(&self.dirs)?
        } else {
            local::ensure_running(&self.dirs).await?
        };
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
