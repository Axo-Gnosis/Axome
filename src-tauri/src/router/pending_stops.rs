use super::{remote_runs::RemoteRunKind, remotes::Backoff, RouterInner};
use axome_core::{errors::ApiError, services::app_state_kv::AppStateKvService, Host};
use axome_protocol::rpc::Request;
use parking_lot::Mutex;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};

const PENDING_STOPS_KEY: &str = "remote:pendingStops";

/// An explicit stop the daemon has not acknowledged. Retry it even after the
/// requesting window closes or the app restarts.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct PendingStop {
    pub(super) server: String,
    pub(super) run_id: String,
    pub(super) kind: RemoteRunKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) folder_path: Option<String>,
}

impl PendingStop {
    pub(super) fn key(&self) -> (String, String) {
        (self.server.clone(), self.run_id.clone())
    }
}

pub(super) struct PendingStops {
    pub(super) map: Mutex<HashMap<(String, String), PendingStop>>,
    running: Mutex<HashSet<String>>,
}

impl PendingStops {
    /// Load stops left unacknowledged by an earlier run of the app.
    pub(super) fn load(host: &Host) -> Self {
        let stored = {
            let db = host.db.read();
            AppStateKvService::get(db.conn(), PENDING_STOPS_KEY)
        };
        let entries: Vec<PendingStop> = match stored {
            Ok(Some(json)) => serde_json::from_str(&json).unwrap_or_else(|error| {
                tracing::error!(%error, "failed to decode pending remote stops");
                Vec::new()
            }),
            Ok(None) => Vec::new(),
            Err(error) => {
                tracing::error!(%error, "failed to read pending remote stops");
                Vec::new()
            }
        };
        Self {
            map: Mutex::new(
                entries
                    .into_iter()
                    .map(|entry| (entry.key(), entry))
                    .collect(),
            ),
            running: Mutex::new(HashSet::new()),
        }
    }

    pub(super) fn persist(&self, host: &Host, pending: &HashMap<(String, String), PendingStop>) {
        let entries: Vec<&PendingStop> = pending.values().collect();
        let json = match serde_json::to_string(&entries) {
            Ok(json) => json,
            Err(error) => {
                tracing::error!(%error, "failed to encode pending remote stops");
                return;
            }
        };
        let db = host.db.write();
        if let Err(error) = AppStateKvService::put(db.conn(), PENDING_STOPS_KEY, &json) {
            tracing::error!(%error, "failed to persist pending remote stops");
        }
    }

    /// Forget `stop` unless a rename re-pointed it at another server while it
    /// was in flight: the old name failing says nothing about the run.
    pub(super) fn forget(&self, host: &Host, stop: &PendingStop) {
        let mut pending = self.map.lock();
        if pending.remove(&stop.key()).is_some() {
            self.persist(host, &pending);
        }
    }

    pub(super) fn drain(&self, router: &Arc<RouterInner>) {
        let servers: HashSet<String> = self
            .map
            .lock()
            .values()
            .map(|stop| stop.server.clone())
            .collect();
        let mut running = self.running.lock();
        for server in servers {
            if !running.insert(server.clone()) {
                continue;
            }
            let router = Arc::downgrade(router);
            // Tauri's runtime: the first drain runs from setup, outside tokio.
            tauri::async_runtime::spawn(async move {
                retry_server_stops(router, server).await;
            });
        }
    }

    pub(super) fn insert(&self, host: &Host, stop: PendingStop) {
        let mut pending = self.map.lock();
        pending.insert(stop.key(), stop);
        self.persist(host, &pending);
    }

    pub(super) fn on_server(&self, server: &str) -> Vec<PendingStop> {
        self.map
            .lock()
            .values()
            .filter(|stop| stop.server == server)
            .cloned()
            .collect()
    }
}

impl RouterInner {
    pub(super) async fn stop_backend_on(
        self: &Arc<Self>,
        server: &str,
        run_id: &str,
        folder_path: &str,
        kind: RemoteRunKind,
    ) -> Result<(), ApiError> {
        let stop = PendingStop {
            server: server.to_owned(),
            run_id: run_id.to_owned(),
            kind,
            folder_path: Some(folder_path.to_owned()),
        };
        let result = self.stop_backend_rpc(&stop).await;
        if let Err(error) = &result {
            if retryable(error) {
                self.pending_stops.insert(&self.host, stop);
                self.drain_pending_stops();
            }
        }
        result
    }

    async fn stop_backend_rpc(self: &Arc<Self>, stop: &PendingStop) -> Result<(), ApiError> {
        let folder = match &stop.folder_path {
            Some(folder) => folder.clone(),
            None => {
                // Older persisted entries have no folder. Discover it only on
                // their original host, never via an unqualified local proxy ID.
                let snapshot = self
                    .call_reply(&stop.server, Request::ActiveWorkList {})
                    .await?
                    .active_work_list()
                    .map_err(ApiError::from)?;
                let row = snapshot
                    .terminals
                    .into_iter()
                    .find(|row| row.run_id == stop.run_id)
                    .ok_or_else(|| {
                        ApiError::NotFound(format!("No active remote terminal: {}", stop.run_id))
                    })?;
                if !stop.kind.matches(&row.kind) {
                    return Err(ApiError::InvalidArgument(format!(
                        "Remote terminal kind changed: {}",
                        stop.run_id
                    )));
                }
                row.folder_path
            }
        };
        let request = stop.kind.stop_request(stop.run_id.clone(), folder);
        let reply = self.call_reply(&stop.server, request).await?;
        match stop.kind {
            RemoteRunKind::Shell => reply.shell_stop(),
            RemoteRunKind::Task => reply.tasks_stop(),
        }
        .map_err(ApiError::from)?;
        self.remote_runs
            .stopped(&self.host, &stop.run_id, &stop.server, stop.kind);
        Ok(())
    }

    pub(super) fn drain_pending_stops(self: &Arc<Self>) {
        self.pending_stops.drain(self);
    }
}

fn retryable(error: &ApiError) -> bool {
    !matches!(error, ApiError::NotFound(_) | ApiError::InvalidArgument(_))
}

/// Each server retries sequentially with its own backoff; an unavailable
/// daemon cannot delay stops headed to another server.
async fn retry_server_stops(router: Weak<RouterInner>, server: String) {
    let mut backoff = Backoff::default();
    loop {
        let Some(inner) = router.upgrade() else {
            return;
        };
        let entries: Vec<PendingStop> = inner.pending_stops.on_server(&server);
        if entries.is_empty() {
            inner.pending_stops.running.lock().remove(&server);
            inner.drain_pending_stops();
            return;
        }
        let mut failed = false;
        for entry in entries {
            match inner.stop_backend_rpc(&entry).await {
                Ok(()) => inner.pending_stops.forget(&inner.host, &entry),
                Err(error) if !retryable(&error) => inner.pending_stops.forget(&inner.host, &entry),
                Err(error) => {
                    failed = true;
                    tracing::warn!(%server, run_id = entry.run_id, %error, "retrying remote stop");
                }
            }
        }
        drop(inner);
        if failed {
            backoff.wait().await;
        } else {
            backoff.reset();
        }
    }
}
