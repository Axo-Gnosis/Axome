//! Member-side mirror. One task owns the events stream and is the only writer
//! until leave or shutdown joins it. Disconnects never invalidate the last copy.
use crate::{auth, context::ServerContext, coordinator, route};
use anyhow::Context;
use axome_client::{parse_id, Client, ClientError, MachineId};
use axome_core::errors::ApiError;
use axome_protocol::{
    machines::{Machine, MachineSource, MemberList, MemberMachine, MemberSync, Membership},
    rpc::{EventFrame, HostEventWire, WireError},
    server_config::{FollowConfig, SharedRelay},
    share::SharedShareHost,
};
use chrono::Utc;
use futures_util::{FutureExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io, path::Path, sync::Arc, time::Duration};
use tokio::{sync::oneshot, task::JoinHandle};

const FILE: &str = "membership.json";
/// A live coordinator that stops answering must not stall the mirror or a join
/// waiting for its first sync; the worker retries after its backoff.
const SYNC_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize)]
struct Mirror {
    coordinator_id: String,
    synced_at: String,
    machines: Vec<MemberMachine>,
    relays: Vec<SharedRelay>,
    #[serde(default)]
    share_hosts: Vec<SharedShareHost>,
}

fn read(data: &Path) -> io::Result<Option<Mirror>> {
    coordinator::read(data, FILE)
}

impl Mirror {
    fn new(key: MachineId, list: MemberList) -> Self {
        Self {
            coordinator_id: key.to_string(),
            synced_at: Utc::now().to_rfc3339(),
            machines: list.machines,
            relays: list.relays,
            share_hosts: list.share_hosts,
        }
    }

    fn grants(&self) -> HashSet<&str> {
        std::iter::once(self.coordinator_id.as_str())
            .chain(self.machines.iter().map(|m| m.id.as_str()))
            .collect()
    }

    fn destinations(self) -> Vec<Machine> {
        self.machines
            .into_iter()
            .filter_map(|m| {
                Some(Machine {
                    id: m.id,
                    name: m.name,
                    addresses: m.addresses?,
                    source: MachineSource::Coordinator,
                })
            })
            .collect()
    }
}

pub(crate) fn relays(data: &Path) -> io::Result<Vec<SharedRelay>> {
    Ok(read(data)?.map(|m| m.relays).unwrap_or_default())
}

pub(crate) fn share_hosts(data: &Path) -> io::Result<Vec<SharedShareHost>> {
    Ok(read(data)?.map(|m| m.share_hosts).unwrap_or_default())
}

pub(crate) fn authorized(data: &Path, id: &str) -> bool {
    match read(data) {
        Ok(Some(m)) => m.coordinator_id == id || m.machines.iter().any(|machine| machine.id == id),
        Ok(None) => false,
        Err(error) => {
            tracing::warn!(%error, "cannot read membership");
            false
        }
    }
}

fn with_declared_coordinator(
    mut destinations: Vec<Machine>,
    follow: Option<&FollowConfig>,
) -> Vec<Machine> {
    let Some(follow) = follow else {
        return destinations;
    };
    if let Some(existing) = destinations.iter_mut().find(|m| m.id == follow.id) {
        existing.name = follow.name.clone();
        for address in &follow.addresses {
            if !existing.addresses.contains(address) {
                existing.addresses.push(address.clone());
            }
        }
    } else {
        destinations.insert(
            0,
            Machine {
                id: follow.id.clone(),
                name: follow.name.clone(),
                addresses: follow.addresses.clone(),
                source: MachineSource::Coordinator,
            },
        );
    }
    destinations
}

fn coordinator_display_name(machines: &[Machine], coordinator_id: &str) -> Option<String> {
    machines
        .iter()
        .find(|remote| remote.id == coordinator_id)
        .map(|remote| remote.name.clone())
}

pub(crate) fn get(
    data: &Path,
    machines: &[Machine],
    follow: Option<&FollowConfig>,
) -> io::Result<Option<Membership>> {
    let mirror = read(data)?;
    if let Some(follow) = follow {
        let synced_at = mirror
            .filter(|m| m.coordinator_id == follow.id)
            .map(|m| m.synced_at)
            .unwrap_or_default();
        let coordinator_name =
            coordinator_display_name(machines, &follow.id).unwrap_or_else(|| follow.name.clone());
        return Ok(Some(Membership {
            coordinator_id: follow.id.clone(),
            coordinator_name,
            synced_at,
            declared: true,
        }));
    }
    Ok(mirror.map(|m| {
        let coordinator_name = coordinator_display_name(machines, &m.coordinator_id)
            .or_else(|| {
                m.machines
                    .iter()
                    .find(|machine| machine.id == m.coordinator_id)
                    .map(|machine| machine.name.clone())
            })
            .unwrap_or_else(|| m.coordinator_id.clone());
        Membership {
            coordinator_id: m.coordinator_id,
            coordinator_name,
            synced_at: m.synced_at,
            declared: false,
        }
    }))
}

pub(crate) struct Worker {
    stop: oneshot::Sender<()>,
    task: JoinHandle<Option<Client>>,
}

/// The coordinator a stored list or declarative `follow` tracks. Checked before the engine starts.
pub(crate) fn resumable(
    data: &Path,
    coordinator: bool,
    follow: Option<&FollowConfig>,
) -> anyhow::Result<(Option<MachineId>, Vec<Machine>)> {
    let mirror =
        read(data).with_context(|| format!("cannot read {}", data.join(FILE).display()))?;
    if let Some(follow) = follow {
        anyhow::ensure!(
            !coordinator,
            "a coordinator cannot follow another coordinator"
        );
        let key = parse_id(&follow.id)?;
        let destinations = match mirror {
            Some(mirror) if mirror.coordinator_id == follow.id => mirror.destinations(),
            Some(_) => {
                // Switched coordinators in config: drop the old mirror so its members are not authorized.
                match std::fs::remove_file(data.join(FILE)) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    result => result?,
                }
                coordinator::sync_committed_dir(data);
                Vec::new()
            }
            None => Vec::new(),
        };
        return Ok((
            Some(key),
            with_declared_coordinator(destinations, Some(follow)),
        ));
    }
    let Some(mirror) = mirror else {
        return Ok((None, Vec::new()));
    };
    anyhow::ensure!(
        !coordinator,
        "Leave the managed machine list before enabling the coordinator"
    );
    Ok((
        Some(parse_id(&mirror.coordinator_id)?),
        mirror.destinations(),
    ))
}

pub(crate) async fn resume(context: &Arc<ServerContext>, key: MachineId) {
    *context.membership.lock().await = Some(start(context.clone(), key, None, None));
}

async fn stop_worker(slot: &mut Option<Worker>) -> Option<Client> {
    let worker = slot.take()?;
    let _ = worker.stop.send(());
    worker.task.await.ok().flatten()
}

pub(crate) async fn stop(context: &ServerContext) {
    let mut slot = context.membership.lock().await;
    finish_removal(&mut slot).await;
}

/// A NotMember worker may still be publishing after unlinking its mirror.
/// Wait for it before a new join installs temporary relay pins.
pub(crate) async fn finish_removal(slot: &mut Option<Worker>) {
    if let Some(client) = stop_worker(slot).await {
        client.close();
    }
}

pub(crate) async fn join(
    context: &Arc<ServerContext>,
    slot: &mut Option<Worker>,
    key: MachineId,
    client: Client,
    relays: Vec<SharedRelay>,
) -> Result<(), ApiError> {
    let list = MemberList {
        machines: Vec::new(),
        relays,
        share_hosts: Vec::new(),
    };
    update(context, Some(Mirror::new(key, list))).await?;
    let (ready, first) = oneshot::channel();
    *slot = Some(start(context.clone(), key, Some(client), Some(ready)));
    // The join is durable even if the first sync fails; retries belong to the worker.
    let _ = first.await;
    Ok(())
}

pub(crate) async fn leave(context: &Arc<ServerContext>) -> Result<(), ApiError> {
    if context.config.follow.is_some() {
        return Err(ApiError::InvalidArgument(
            "This machine follows a coordinator declared in configuration. Remove `follow` from server.jsonc to leave.".into(),
        ));
    }
    let mut slot = context.membership.lock().await;
    let data = context.dirs.data.clone();
    let Some(mirror) = tokio::task::spawn_blocking(move || read(&data)).await?? else {
        return Ok(());
    };
    let key =
        parse_id(&mirror.coordinator_id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
    let client = stop_worker(&mut slot).await;
    // A disconnected worker may be backing off. Try once without delaying leave indefinitely.
    let response = tokio::time::timeout(Duration::from_secs(2), async {
        let client = match client {
            Some(client) => client,
            None => connect(context, key).await.ok()?,
        };
        let result = client.machines_leave().await;
        client.close();
        Some(result)
    })
    .await;
    // Offline notification is best effort. An explicit grant handoff failure
    // is different: keep the mirror so the user can retry after repair.
    if let Ok(Some(Err(ClientError::Wire(error)))) = response {
        if !matches!(error, WireError::Unauthorized { .. }) {
            *slot = Some(start(context.clone(), key, None, None));
            return Err(ApiError::InvalidArgument(
                "The coordinator could not save your departure. You are still following its list. Try leaving again.".into(),
            ));
        }
    }
    if let Err(error) = update(context, None).await {
        *slot = Some(start(context.clone(), key, None, None));
        return Err(error);
    }
    Ok(())
}

async fn connect(context: &ServerContext, key: MachineId) -> anyhow::Result<Client> {
    let address = route::machine_hints(context, key).map_err(anyhow::Error::msg)?;
    Ok(route::dial(context, key, &address).await?)
}

/// Why `follow` returned without an error.
enum End {
    Stopped,
    NotMember,
}

/// The worker returns its live client only when stopped, for `leave` to reuse.
fn start(
    context: Arc<ServerContext>,
    key: MachineId,
    mut client: Option<Client>,
    mut first: Option<oneshot::Sender<()>>,
) -> Worker {
    let (stop, mut stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut delay = 1;
        loop {
            let connected = match client.take() {
                Some(client) => Ok(client),
                None => tokio::select! {
                    _ = &mut stopped => return None,
                    result = connect(&context, key) => result,
                },
            };
            let error = match connected {
                Ok(client) => {
                    let result =
                        follow(&context, key, &client, &mut stopped, &mut first, &mut delay).await;
                    match result {
                        Ok(End::Stopped) => return Some(client),
                        Ok(End::NotMember) => {
                            client.close();
                            // A failed cleanup keeps the worker: the next sync retries it.
                            match update(&context, None).await {
                                Ok(()) if context.config.follow.is_some() => {
                                    // Declarative `follow` keeps retrying: the coordinator may
                                    // not have finished switching to a config that lists us yet.
                                    anyhow::anyhow!(
                                        "coordinator does not list this machine yet; will retry"
                                    )
                                }
                                Ok(()) => {
                                    tracing::info!("the coordinator no longer lists this machine; dropped its machine list");
                                    return None;
                                }
                                Err(error) => error.into(),
                            }
                        }
                        Err(error) => {
                            client.close();
                            error
                        }
                    }
                }
                Err(error) => error,
            };
            first.take();
            tracing::warn!(%error, "coordinator sync interrupted");
            tokio::select! {
                _ = &mut stopped => return None,
                _ = route::backoff(&mut delay) => {},
            }
        }
    });
    Worker { stop, task }
}

async fn follow(
    context: &Arc<ServerContext>,
    key: MachineId,
    client: &Client,
    stopped: &mut oneshot::Receiver<()>,
    first: &mut Option<oneshot::Sender<()>>,
    delay: &mut u64,
) -> anyhow::Result<End> {
    let config = &context.config;
    let network = context.network.get(context).await?;
    // Sync before opening events: a removed member is unpaired, and an
    // unpaired events open closes the connection before it hears `NotMember`.
    // The sync right after the open catches changes made in between.
    let mut stream = None;
    loop {
        let addresses = config.network().then(|| config.addresses(&network, None));
        let reply = tokio::select! {
            _ = &mut *stopped => return Ok(End::Stopped),
            result = tokio::time::timeout(SYNC_TIMEOUT, client.machines_sync(addresses.clone())) => result.map_err(|_| {
                anyhow::anyhow!("coordinator did not answer the machine list sync within {} seconds", SYNC_TIMEOUT.as_secs())
            })??,
        };
        let MemberSync::Members(machines) = reply else {
            return Ok(End::NotMember);
        };
        update(context, Some(Mirror::new(key, machines))).await?;
        let Some(events) = stream.as_mut() else {
            let events = tokio::select! {
                _ = &mut *stopped => return Ok(End::Stopped),
                events = tokio::time::timeout(SYNC_TIMEOUT, client.events()) => events.map_err(|_| {
                    anyhow::anyhow!("coordinator did not open its events stream within {} seconds", SYNC_TIMEOUT.as_secs())
                })??,
            };
            // A `Resync` may hide a lost `MachinesChanged`: sync afresh.
            stream = Some(Box::pin(events.filter(|frame| {
                std::future::ready(matches!(
                    frame,
                    Err(_)
                        | Ok(EventFrame::Resync)
                        | Ok(EventFrame::Host {
                            host: None,
                            event: HostEventWire::MachinesChanged(())
                        })
                ))
            })));
            continue;
        };
        if let Some(ready) = first.take() {
            let _ = ready.send(());
        }
        *delay = 1;
        // The pinned stream buffers changes during the request and disk write.
        // Drain that burst into exactly one follow-up, never concurrent syncs.
        tokio::select! {
            _ = &mut *stopped => return Ok(End::Stopped),
            event = events.next() => { event.transpose()?.ok_or_else(|| anyhow::anyhow!("events stream closed"))?; },
            _ = async {
                // An update during the RPC predates the new watcher.
                if addresses == config.network().then(|| config.addresses(&network, None)) {
                    network.addresses_changed().await;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }, if config.network() => {},
        }
        while let Some(event) = events.next().now_or_never() {
            event
                .transpose()?
                .ok_or_else(|| anyhow::anyhow!("events stream closed"))?;
        }
    }
}

/// Under the pairing lock, so a concurrent direct grant or revocation cannot
/// race the effective access check after replacing the mirror.
fn commit(context: &ServerContext, next: Option<Mirror>) -> io::Result<(Vec<Machine>, bool, bool)> {
    let data = &context.dirs.data;
    let previous = read(data)?;
    if let Some(mirror) = &next {
        coordinator::write(data, FILE, mirror)?;
    } else if previous.is_some() {
        std::fs::remove_file(data.join(FILE))?;
        coordinator::sync_committed_dir(data);
    }
    let relays_changed = previous.as_ref().map(|m| &m.relays) != next.as_ref().map(|m| &m.relays);
    let share_hosts_changed =
        previous.as_ref().map(|m| &m.share_hosts) != next.as_ref().map(|m| &m.share_hosts);
    if let Some(previous) = previous {
        let retained = next.as_ref().map(Mirror::grants).unwrap_or_default();
        let mut removed = previous.grants();
        removed.retain(|id| !retained.contains(id));
        if !removed.is_empty() {
            // Check the remaining grants once, not the entire new mirror for
            // each removed peer. A broken roster cannot negate direct grants.
            let paired = auth::list_devices(context).unwrap_or_else(|error| {
                tracing::warn!(%error, "cannot read coordinator roster");
                auth::direct_devices(
                    &context.dirs.config,
                    context.config.authorized_keys_file.as_deref(),
                )
            });
            for device in paired {
                removed.remove(device.id.as_str());
            }
            if let Some(follow) = &context.config.follow {
                removed.remove(follow.id.as_str());
            }
            for key in removed.into_iter().filter_map(|id| parse_id(id).ok()) {
                let _ = context.revoked.send(key);
            }
        }
    }
    Ok((
        with_declared_coordinator(
            next.map(Mirror::destinations).unwrap_or_default(),
            context.config.follow.as_ref(),
        ),
        relays_changed,
        share_hosts_changed,
    ))
}

/// NotMember runs inside the worker, so this must never acquire the
/// membership lock held by join and stop.
async fn update(context: &Arc<ServerContext>, next: Option<Mirror>) -> Result<(), ApiError> {
    let (machines, relays_changed, share_hosts_changed) = {
        let _pairing = context.pairing.lock().await;
        let context = context.clone();
        tokio::task::spawn_blocking(move || commit(&context, next)).await??
    };
    context.mirror_changed(machines).await;
    if share_hosts_changed {
        context.share_backend.refresh_async().await;
        context.shares_changed();
    }
    if relays_changed {
        context.config_changed();
        // The slot owns retries even after leave or NotMember stops this worker.
        let _ = context.network.refresh_relays(context).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RunningConfig;
    use axome_client::Identity;
    use axome_core::HostDirs;
    use std::fs;

    #[tokio::test]
    async fn revocation_is_immediate_and_relay_retry_outlives_leave() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let dirs = HostDirs::under(temp.path());
        fs::create_dir_all(&dirs.data)?;
        let token = temp.path().join("token");
        fs::write(&token, "first")?;
        let identity = Identity::load_or_generate(&dirs.config, "server")?;
        let coordinator = Identity::load_or_generate(&dirs.data, "coordinator")?.id();
        let peer = Identity::load_or_generate(&dirs.data, "peer")?.id();
        let config = RunningConfig::new(
            identity.id(),
            dirs.config.join("server.jsonc"),
            None,
            &serde_json::from_value(serde_json::json!({
                "relays": [{"url": "http://127.0.0.1:1", "tokenFile": token}]
            }))?,
        );
        // Existing mirrors encoded addresses as arrays. Even an empty array
        // is a destination, unlike a member who accepts no connections.
        let path = dirs.data.join(FILE);
        fs::write(&path, "{")?;
        assert!(resumable(&dirs.data, false, None).is_err());
        coordinator::write(
            &dirs.data,
            FILE,
            &serde_json::json!({
                "coordinator_id": coordinator.to_string(), "synced_at": "2026-01-01T00:00:00Z",
                "machines": [{"id": peer.to_string(), "name": "peer", "addresses": []}],
                "relays": [{"url": "http://127.0.0.1:2"}]
            }),
        )?;
        let (key, managed) = resumable(&dirs.data, false, None)?;
        assert_eq!(key, Some(coordinator));
        assert_eq!(managed.len(), 1);
        let share_backend = Arc::new(crate::share::IrohShareBackend::new(
            dirs.clone(),
            "test".into(),
        ));
        let context = Arc::new(ServerContext::new(
            identity.id(),
            identity,
            dirs,
            config,
            tokio::sync::broadcast::channel(16).0,
            managed,
            share_backend,
        ));
        let network = context.network.get(&context).await?;
        let mut revoked = context.revoked.subscribe();
        let mut mirror = read(&context.dirs.data)?.unwrap();
        mirror.machines[0].addresses = None;
        update(&context, Some(mirror)).await?;
        assert!(route::machine_hints(&context, peer).is_err());
        assert!(authorized(&context.dirs.data, &peer.to_string()));
        assert!(revoked.is_empty());

        fs::remove_file(&token)?;
        let mut mirror = read(&context.dirs.data)?.unwrap();
        mirror.machines.clear();
        mirror.relays[0].url = "http://127.0.0.1:3".into();
        update(&context, Some(mirror)).await?;
        assert_eq!(revoked.try_recv()?, peer);

        // A second sync with unchanged relays must not clear the pending retry.
        update(&context, read(&context.dirs.data)?).await?;
        fs::write(&token, "repaired")?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while !network
                .address_of(peer, &[])
                .await
                .relay_urls()
                .any(|url| url.port() == Some(3))
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await?;

        fs::remove_file(&token)?;
        update(&context, None).await?;
        assert_eq!(revoked.try_recv()?, coordinator);
        assert!(!path.exists());
        assert_eq!(network.address_of(peer, &[]).await.relay_urls().count(), 2);

        // No worker, coordinator, new request or roster edit to drive repair.
        fs::write(token, "repaired")?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while network.address_of(peer, &[]).await.relay_urls().count() != 1 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await?;
        context.network.stop().await;
        Ok(())
    }
}
