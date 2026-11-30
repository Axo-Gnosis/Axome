use super::{remote_runs::RemoteRunKind, remotes::Backoff, RouterInner};
use axome_core::{errors::ApiError, services::app_state_kv::AppStateKvService, Host};
use axome_protocol::rpc::Request;
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::Value;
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
    // Preserve individual undecodable records. If the whole queue could not be
    // read, its contents are unknown and must not be replaced at all.
    unreadable_records: Option<Vec<Value>>,
}

impl PendingStops {
    /// Load stops left unacknowledged by an earlier run of the app.
    pub(super) fn load(host: &Host) -> Self {
        let stored = {
            let db = host.db.read();
            AppStateKvService::get_json::<Vec<Value>>(db.conn(), PENDING_STOPS_KEY)
        };
        let mut pending = HashMap::new();
        let mut retired_legacy = false;
        let unreadable_records = match stored {
            Ok(records) => {
                let mut unreadable = Vec::new();
                for (index, record) in records.unwrap_or_default().into_iter().enumerate() {
                    if record.get("kind").and_then(Value::as_str) == Some("session") {
                        // Session PTYs no longer exist. This kind is disk-only.
                        retired_legacy = true;
                        continue;
                    }
                    match PendingStop::deserialize(&record) {
                        Ok(stop) => {
                            pending.insert(stop.key(), stop);
                        }
                        Err(error) => {
                            tracing::error!(index, %error, "failed to decode pending remote stop");
                            unreadable.push(record);
                        }
                    }
                }
                Some(unreadable)
            }
            Err(error) => {
                tracing::error!(%error, "failed to read pending remote stops");
                None
            }
        };
        let queue = Self {
            map: Mutex::new(pending),
            running: Mutex::new(HashSet::new()),
            unreadable_records,
        };
        if retired_legacy {
            queue.persist(host, &queue.map.lock());
        }
        queue
    }

    pub(super) fn persist(&self, host: &Host, pending: &HashMap<(String, String), PendingStop>) {
        let Some(unreadable) = &self.unreadable_records else {
            tracing::error!("cannot persist pending remote stops over an unreadable queue");
            return;
        };
        #[derive(serde::Serialize)]
        #[serde(untagged)]
        enum StoredStop<'a> {
            Pending(&'a PendingStop),
            Unreadable(&'a Value),
        }
        let entries: Vec<_> = pending
            .values()
            .map(StoredStop::Pending)
            .chain(unreadable.iter().map(StoredStop::Unreadable))
            .collect();
        let db = host.db.write();
        if let Err(error) = AppStateKvService::put_json(db.conn(), PENDING_STOPS_KEY, &entries) {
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
