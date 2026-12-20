//! Member-side mirror. One task owns the events stream and is the only writer
//! until leave or shutdown joins it. Disconnects never invalidate the last copy.
use crate::{auth, coordinator, dispatch::ServerContext, route};
use anyhow::Context;
use axome_client::{parse_id, MachineId, RemoteClient, RemoteError};
use axome_core::{errors::ApiError, HostDirs};
use axome_protocol::{
    machines::{MemberList, MemberMachine, MemberSync, Membership},
    rpc::{EventFrame, HostEventWire},
    server_config::SharedRelay,
    settings::MachineSettings,
};
use chrono::Utc;
use futures_util::{FutureExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::Path, sync::Arc, time::Duration};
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
}

fn read(data: &Path) -> io::Result<Option<Mirror>> {
    coordinator::read(data, FILE)
}

pub(crate) fn machines(data: &Path) -> io::Result<Vec<MemberMachine>> {
    Ok(read(data)?.map(|m| m.machines).unwrap_or_default())
}

pub(crate) fn relays(data: &Path) -> io::Result<Vec<SharedRelay>> {
    Ok(read(data)?.map(|m| m.relays).unwrap_or_default())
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

pub(crate) fn get(
    data: &Path,
    machines: &BTreeMap<String, MachineSettings>,
) -> io::Result<Option<Membership>> {
    Ok(read(data)?.map(|m| {
        let coordinator_name = machines
            .iter()
            .find(|(_, remote)| remote.id == m.coordinator_id)
            .map(|(name, _)| name.clone())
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
        }
    }))
}

pub(crate) struct Worker {
    stop: oneshot::Sender<()>,
    task: JoinHandle<Option<RemoteClient>>,
}

/// The coordinator a stored list follows. Checked before the engine starts.
pub(crate) fn resumable(data: &Path, coordinator: bool) -> anyhow::Result<Option<MachineId>> {
    let Some(mirror) =
        read(data).with_context(|| format!("cannot read {}", data.join(FILE).display()))?
    else {
        return Ok(None);
    };
    anyhow::ensure!(
        !coordinator,
        "Leave the managed machine list before enabling the coordinator"
    );
    Ok(Some(parse_id(&mirror.coordinator_id)?))
}

pub(crate) async fn resume(context: &Arc<ServerContext>, key: MachineId) {
    *context.membership.lock().await = Some(start(context.clone(), key, None, None));
}

async fn stop_worker(slot: &mut Option<Worker>) -> Option<RemoteClient> {
    let worker = slot.take()?;
    let _ = worker.stop.send(());
    worker.task.await.ok().flatten()
}

pub(crate) async fn stop(context: &ServerContext) {
    let mut slot = context.membership.lock().await;
    if let Some(client) = stop_worker(&mut slot).await {
        client.close();
    }
}

pub(crate) async fn join(
    context: &Arc<ServerContext>,
    slot: &mut Option<Worker>,
    key: MachineId,
    client: RemoteClient,
    relays: Vec<SharedRelay>,
) -> Result<(), ApiError> {
    let data = context.dirs.data.clone();
    tokio::task::spawn_blocking(move || {
        coordinator::write(
            &data,
            FILE,
            &Mirror {
                coordinator_id: key.to_string(),
                synced_at: Utc::now().to_rfc3339(),
                machines: Vec::new(),
                relays,
            },
        )
    })
    .await??;
    context.config_changed();
    let (ready, first) = oneshot::channel();
    *slot = Some(start(context.clone(), key, Some(client), Some(ready)));
    // The join is durable even if the first sync fails; retries belong to the worker.
    if first.await.is_err() {
        context.machines_changed();
    }
    Ok(())
}

pub(crate) async fn leave(context: &Arc<ServerContext>) -> Result<(), ApiError> {
    let mut slot = context.membership.lock().await;
    let client = stop_worker(&mut slot).await;
    let data = context.dirs.data.clone();
    let Some(mirror) = tokio::task::spawn_blocking(move || read(&data)).await?? else {
        return Ok(());
    };
    let key =
        parse_id(&mirror.coordinator_id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
    // A disconnected worker may be backing off. Try once without delaying leave indefinitely.
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        let client = match client {
            Some(client) => client,
            None => connect(context, key).await?,
        };
        let _ = client.machines_leave().await;
        client.close();
        Ok::<_, anyhow::Error>(())
    })
    .await;
    match forget(context, mirror).await {
        Ok(relays) => relays.map_err(|e| ApiError::InvalidArgument(e.to_string())),
        Err(error) => {
            *slot = Some(start(context.clone(), key, None, None));
            Err(error.into())
        }
    }
}

/// Drop the list on this machine: the mirror, the access its machines had
/// through it, and its relays. Direct pairings stay. Shared by leave and a
/// worker told `NotMember`. `Err` means the mirror is still on disk; the inner
/// result is the relay refresh, and config listeners hear about it either way.
async fn forget(context: &ServerContext, mirror: Mirror) -> io::Result<Result<(), RemoteError>> {
    tokio::fs::remove_file(context.dirs.data.join(FILE)).await?;
    let mut removed: Vec<_> = mirror.machines.into_iter().map(|m| m.id).collect();
    if !removed.contains(&mirror.coordinator_id) {
        removed.push(mirror.coordinator_id);
    }
    invalidate(context, removed).await;
    let relays = context.network.refresh_relays(context).await;
    context.config_changed();
    Ok(relays)
}

/// The coordinator no longer lists this machine. Runs inside the worker, so it
/// must not take the membership lock that `join` and `stop` hold while they
/// wait for the worker.
async fn removed(context: &ServerContext) -> anyhow::Result<()> {
    let data = context.dirs.data.clone();
    let Some(mirror) = tokio::task::spawn_blocking(move || read(&data)).await?? else {
        return Ok(());
    };
    if let Err(error) = forget(context, mirror).await? {
        tracing::warn!(%error, "cannot refresh relays after leaving the machine list");
    }
    tracing::info!("the coordinator no longer lists this machine; dropped its machine list");
    Ok(())
}

async fn connect(context: &ServerContext, key: MachineId) -> anyhow::Result<RemoteClient> {
    let address = route::machine_hints(context, key)
        .await
        .map_err(anyhow::Error::msg)?;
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
    mut client: Option<RemoteClient>,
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
                            match removed(&context).await {
                                Ok(()) => return None,
                                Err(error) => error,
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
    context: &ServerContext,
    key: MachineId,
    client: &RemoteClient,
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
        let dirs = context.dirs.clone();
        let (removed, changed) =
            tokio::task::spawn_blocking(move || replace(&dirs, key, machines)).await??;
        if changed {
            context.network.refresh_relays(context).await?;
            context.config_changed();
        }
        invalidate(context, removed).await;
        if let Some(ready) = first.take() {
            let _ = ready.send(());
        }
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

fn replace(dirs: &HostDirs, key: MachineId, list: MemberList) -> io::Result<(Vec<String>, bool)> {
    let previous = read(&dirs.data)?;
    let changed = previous.as_ref().is_none_or(|m| m.relays != list.relays);
    let mirror = Mirror {
        coordinator_id: key.to_string(),
        synced_at: Utc::now().to_rfc3339(),
        machines: list.machines,
        relays: list.relays,
    };
    coordinator::write(&dirs.data, FILE, &mirror)?;
    let removed = previous
        .into_iter()
        .flat_map(|m| m.machines)
        .filter(|m| !mirror.machines.iter().any(|new| new.id == m.id))
        .map(|m| m.id)
        .collect();
    Ok((removed, changed))
}

async fn invalidate(context: &ServerContext, removed: Vec<String>) {
    for id in removed {
        let Ok(key) = parse_id(&id) else {
            continue;
        };
        let dirs = context.dirs.clone();
        let extra = context.config.authorized_keys_file.clone();
        if !tokio::task::spawn_blocking(move || {
            auth::is_authorized(&dirs.config, &dirs.data, key, extra.as_deref())
        })
        .await
        .unwrap_or(false)
        {
            let _ = context.revoked.send(key);
        }
        if route::machine_hints(context, key).await.is_err() {
            route::close_machine(context, &id).await;
        }
    }
    context.machines_changed();
}
