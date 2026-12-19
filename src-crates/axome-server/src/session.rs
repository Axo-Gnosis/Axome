use crate::{events::HostEvents, folders::FolderRegistry, relay::Upstream};
use axome_client::Fingerprint;
use axome_core::Host;
use axome_protocol::rpc::WireError;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::{watch, Mutex};

pub(crate) struct Session {
    pub fingerprint: Option<Fingerprint>,
    pub peer: Option<std::net::IpAddr>,
    pub local_ip: Option<std::net::IpAddr>,
    pub authorized: bool,
    pub local: bool,
    /// Only local QUIC clients and this service's web page can route.
    pub can_route: bool,
    pub upstreams: HashMap<String, Arc<Upstream>>,
    pub forwarded: HostEvents,
    pub subscriber_id: String,
    pub folders: HashSet<PathBuf>,
    pub folder_aliases: HashMap<PathBuf, PathBuf>,
    pub next_events: u64,
    pub events: Option<(u64, watch::Sender<bool>)>,
}

impl Session {
    pub(crate) fn new(fingerprint: Option<Fingerprint>, authorized: bool, local: bool) -> Self {
        Self {
            fingerprint,
            peer: None,
            local_ip: None,
            authorized,
            local,
            can_route: local,
            upstreams: HashMap::new(),
            forwarded: tokio::sync::broadcast::channel(1024).0,
            subscriber_id: uuid::Uuid::new_v4().to_string(),
            folders: HashSet::new(),
            folder_aliases: HashMap::new(),
            next_events: 0,
            events: None,
        }
    }

    pub(crate) fn require_paired(&self) -> Result<(), WireError> {
        if self.authorized {
            Ok(())
        } else {
            Err(unauthorized("client is not paired with this server"))
        }
    }
}

pub(crate) fn unauthorized(message: &str) -> WireError {
    WireError::Unauthorized {
        message: message.to_string(),
    }
}

/// Attempts every release and reports the first failure. Released folders
/// leave the Session first, so a failure is never retried blindly: a
/// JoinError may follow a partially applied reference-count decrement.
pub(crate) async fn cleanup_session(
    host: &Arc<Host>,
    registry: &Arc<FolderRegistry>,
    session: &Mutex<Session>,
) -> Result<(), WireError> {
    let (folders, subscriber_id) = {
        let mut session = session.lock().await;
        for (_, upstream) in session.upstreams.drain() {
            upstream.close();
        }
        if let Some((_, stop)) = session.events.take() {
            let _ = stop.send(true);
        }
        (
            std::mem::take(&mut session.folders),
            session.subscriber_id.clone(),
        )
    };
    let mut result = Ok(());
    for folder in folders {
        if let Err(error) = registry
            .release_claimed(host, folder, subscriber_id.clone())
            .await
        {
            result = result.and(Err(error));
        }
    }
    let admission = Arc::clone(&host.admission).read_owned().await;
    let host = Arc::clone(host);
    if let Err(error) = tokio::task::spawn_blocking(move || {
        let _admission = admission;
        host.file_watchers.release_subscriber(&subscriber_id);
    })
    .await
    {
        result = result.and(Err(WireError::Internal {
            message: format!("connection resource release task failed: {error}"),
        }));
    }
    result
}

#[cfg(test)]
pub(crate) fn paired_session(id: &str) -> Mutex<Session> {
    let mut session = Session::new(Some(Fingerprint([0; 32])), true, false);
    session.subscriber_id = id.into();
    Mutex::new(session)
}
