use crate::EventSink;
use axome_client::{
    local::{self, LocalServiceError},
    Client,
};
use axome_protocol::{errors::ApiError, local::HostDirs};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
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

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConnectMode {
    Bootstrap,
    Discover,
    Retry,
}

#[derive(Default)]
enum Quit {
    #[default]
    None,
    Announcing,
    AwaitingRetry,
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
    generation: u64,
    quit: Quit,
    /// Connections handed out in this generation across all windows.
    live: usize,
}

/// Counts toward `Connected` until dropped, so a stale connection that ends
/// after a newer one connected cannot report the service as lost.
pub struct Live {
    service: Arc<LocalService>,
    generation: u64,
}

impl Live {
    /// A successful dial alone is not a successful Retry: both subscribing
    /// and installing this window's pipe can still fail.
    pub(crate) fn pipe_ready(&self) {
        self.service.update(|state| {
            if self.generation == state.generation && matches!(state.quit, Quit::AwaitingRetry) {
                state.quit = Quit::None;
                state.status = LocalServiceStatus::Connected;
            }
        });
    }

    /// Claim this shutdown once. A sibling's late close cannot start a second
    /// attempt, even after a veto and a successful Retry.
    pub(crate) fn begin_quit(&self) -> bool {
        let mut state = self.service.state.lock();
        if self.generation != state.generation {
            return false;
        }
        state.generation += 1;
        state.live = 0;
        state.quit = Quit::Announcing;
        true
    }

    pub(crate) fn quit_announced(&self) {
        self.service.update(|state| {
            state.quit = Quit::AwaitingRetry;
            state.status = LocalServiceStatus::Unavailable {
                message: STOPPED.into(),
                can_start: true,
            };
        });
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.service.update(|state| {
            if self.generation != state.generation {
                return;
            }
            state.live -= 1;
            if state.live == 0 {
                if matches!(state.quit, Quit::AwaitingRetry) {
                    state.status = LocalServiceStatus::Unavailable {
                        message: "Could not reconnect to the Axome service. Retry to connect."
                            .into(),
                        can_start: true,
                    };
                } else if matches!(state.status, LocalServiceStatus::Connected) {
                    state.status = LocalServiceStatus::Reconnecting;
                }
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

    fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock();
        let before = state.status.clone();
        let result = change(&mut state);
        if state.status != before {
            // Notify under the lock so windows see statuses in the order they were set.
            let _ = (self.notify)(state.status.clone());
        }
        result
    }

    fn set(&self, status: LocalServiceStatus) {
        self.update(|state| state.status = status);
    }

    pub async fn restart(&self) -> Result<(), ApiError> {
        let dirs = self.dirs.clone();
        tokio::task::spawn_blocking(move || {
            let service = local::discover_running(&dirs)
                .map_err(|error| ApiError::Service(error.to_string()))?;
            if !service.managed {
                return Err(ApiError::InvalidArgument(
                    "This service is not a user systemd unit; restart it where it was started"
                        .into(),
                ));
            }
            local::restart_unit().map_err(|error| ApiError::Service(error.to_string()))
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))??;
        self.set(LocalServiceStatus::Starting);
        Ok(())
    }

    fn connected(self: &Arc<Self>, generation: u64) -> Result<Live, ApiError> {
        self.update(|state| {
            if generation != state.generation {
                return Err(ApiError::Service(STOPPED.into()));
            }
            state.live += 1;
            if matches!(state.quit, Quit::None) {
                state.status = LocalServiceStatus::Connected;
            }
            Ok(Live {
                service: self.clone(),
                generation,
            })
        })
    }

    pub async fn connect(self: &Arc<Self>, mode: ConnectMode) -> Result<(Client, Live), ApiError> {
        let generation = {
            let state = self.state.lock();
            match state.quit {
                Quit::None => (),
                Quit::AwaitingRetry if mode == ConnectMode::Retry => (),
                _ => return Err(ApiError::Service(STOPPED.into())),
            }
            state.generation
        };
        let start = mode != ConnectMode::Discover;
        match self.dial_local(start, generation).await {
            Ok(client) => Ok((client, self.connected(generation)?)),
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
                            LocalServiceError::NoUnit | LocalServiceError::NotRunning
                        ),
                    },
                };
                self.update(|state| {
                    if generation == state.generation {
                        state.status = status;
                    }
                });
                Err(ApiError::Service(error.to_string()))
            }
        }
    }

    async fn dial_local(&self, start: bool, generation: u64) -> Result<Client, LocalServiceError> {
        let service = match local::discover(&self.dirs) {
            Err(LocalServiceError::NotRunning) if start => {
                self.update(|state| {
                    if generation != state.generation {
                        return Err(LocalServiceError::NotRunning);
                    }
                    state.status = LocalServiceStatus::Starting;
                    Ok(())
                })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_sibling_quit_cannot_end_the_retried_connection() {
        let root = tempfile::tempdir().unwrap();
        let service = Arc::new(LocalService::new(
            HostDirs::under(root.path()),
            Arc::new(|_| Ok(())),
        ));
        let first = service.connected(0).unwrap();
        let sibling = service.connected(0).unwrap();
        assert!(first.begin_quit());
        first.quit_announced();
        assert!(service.connected(0).is_err(), "a delayed open is stale");
        let retry = service.connected(1).unwrap();
        retry.pipe_ready();
        assert!(!sibling.begin_quit());
        drop((first, sibling));
        assert_eq!(service.status(), LocalServiceStatus::Connected);
        assert!(retry.begin_quit());
    }
}
