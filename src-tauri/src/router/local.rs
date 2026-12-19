use super::{target::LOCAL, RouterInner, WorkspaceRouter};
use crate::host_events::DesktopEvent;
use axome_protocol::errors::ApiError;
use axome_remote::{
    local::{self, LocalServiceError},
    RemoteClient,
};
use serde::Serialize;
use std::sync::atomic::Ordering;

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

impl WorkspaceRouter {
    pub fn local_service_status(&self) -> LocalServiceStatus {
        self.inner.local_status.borrow().clone()
    }

    /// Background reconnects may discover a manually started service, but must
    /// not undo a stop requested by this desktop.
    pub fn hold_local_autostart(&self) {
        self.inner
            .local_autostart_held
            .store(true, Ordering::Release);
        self.inner
            .set_local_status(LocalServiceStatus::Unavailable {
                message: STOPPED.into(),
                can_start: true,
            });
    }

    pub fn retry_local(&self) {
        self.inner
            .local_autostart_held
            .store(false, Ordering::Release);
        self.inner.set_local_status(LocalServiceStatus::Starting);
        let router = self.clone();
        tauri::async_runtime::spawn(async move {
            let slot = router.inner.slot(LOCAL);
            // Bypass any pending backoff and discard a pre-restart connection
            // even if QUIC hasn't noticed the old process exiting yet.
            slot.stop_events();
            if let Some(stale) = slot.cached.lock().await.take() {
                stale.client.close();
            }
            let _ = router.connect_local().await;
        });
    }

    pub async fn connect_local(&self) -> Result<(), ApiError> {
        self.inner.client(LOCAL).await.map(|_| ())
    }
}

impl RouterInner {
    pub(super) fn set_local_status(&self, status: LocalServiceStatus) {
        if status == LocalServiceStatus::Reconnecting
            && self.local_autostart_held.load(Ordering::Acquire)
        {
            return;
        }
        if self.local_status.send_replace(status.clone()) != status {
            let _ = (self.events)(DesktopEvent::LocalServiceStatus(status));
        }
    }

    pub(super) async fn connect_local_service(&self) -> Result<RemoteClient, ApiError> {
        let held = self.local_autostart_held.load(Ordering::Acquire);
        match self.dial_local(held).await {
            Ok((client, version)) => {
                self.set_local_status(LocalServiceStatus::Connected { version });
                Ok(client)
            }
            Err(LocalServiceError::NotRunning) if held => {
                self.set_local_status(LocalServiceStatus::Unavailable {
                    message: STOPPED.into(),
                    can_start: true,
                });
                Err(ApiError::Remote(STOPPED.into()))
            }
            Err(error) => {
                let message = error.to_string();
                self.set_local_status(match error {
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
