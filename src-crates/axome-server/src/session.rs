use crate::{events::HostEvents, folders::FolderRegistry, route::Upstream};
use axome_client::MachineId;
use axome_core::Host;
use axome_protocol::rpc::WireError;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::{watch, Mutex};

/// Who is on the other end of a session.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Client {
    /// A client on this computer, over the loopback listener.
    Local,
    /// This service's web page.
    Web,
    /// Another machine over the network listener.
    Machine { id: MachineId, paired: bool },
    /// A registered `axome-share` host syncing coordinator policy (one-way trust).
    ShareHost { id: MachineId },
}

pub(crate) struct Session {
    /// Private so that only a successful `Pair` can change it.
    client: Client,
    pub upstreams: HashMap<String, Arc<Upstream>>,
    pub forwarded: HostEvents,
    pub subscriber_id: String,
    pub folders: HashSet<PathBuf>,
    pub folder_aliases: HashMap<PathBuf, PathBuf>,
    pub next_events: u64,
    pub events: Option<(u64, watch::Sender<bool>)>,
}

impl Session {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            upstreams: HashMap::new(),
            forwarded: tokio::sync::broadcast::channel(1024).0,
            subscriber_id: uuid::Uuid::new_v4().to_string(),
            folders: HashSet::new(),
            folder_aliases: HashMap::new(),
            next_events: 0,
            events: None,
        }
    }

    pub(crate) fn is_local(&self) -> bool {
        matches!(self.client, Client::Local)
    }

    /// Only clients on this computer and this service's web page route.
    pub(crate) fn can_route(&self) -> bool {
        matches!(self.client, Client::Local | Client::Web)
    }

    pub(crate) fn is_share_host(&self) -> bool {
        matches!(self.client, Client::ShareHost { .. })
    }

    pub(crate) fn share_host_id(&self) -> Option<MachineId> {
        match self.client {
            Client::ShareHost { id } => Some(id),
            Client::Local | Client::Web | Client::Machine { .. } => None,
        }
    }

    pub(crate) fn require_paired(&self) -> Result<(), WireError> {
        match self.client {
            Client::Machine { paired: false, .. } => {
                Err(unauthorized("client is not paired with this server"))
            }
            Client::ShareHost { .. } => Err(unauthorized(
                "share host is not permitted to perform this action",
            )),
            Client::Local | Client::Web | Client::Machine { paired: true, .. } => Ok(()),
        }
    }

    /// The peer's key: only a machine has one that means anything off this computer.
    pub(crate) fn machine_id(&self) -> Option<MachineId> {
        match self.client {
            Client::Machine { id, .. } => Some(id),
            Client::Local | Client::Web | Client::ShareHost { .. } => None,
        }
    }

    /// Record a successful `Pair`.
    pub(crate) fn set_paired(&mut self) {
        if let Client::Machine { paired, .. } = &mut self.client {
            *paired = true;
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
    let mut session = Session::new(Client::Machine {
        id: iroh::SecretKey::generate().public(),
        paired: true,
    });
    session.subscriber_id = id.into();
    Mutex::new(session)
}
