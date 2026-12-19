//! Member-side mirror. One task owns the events stream and is the only writer
//! until leave or shutdown joins it. Disconnects never invalidate the last copy.
use crate::{auth, coordinator, dispatch::ServerContext, relay};
use axome_client::{Fingerprint, RemoteClient};
use axome_core::{errors::ApiError, HostDirs};
use axome_protocol::{
    machines::{MemberMachine, Membership, Reachable},
    rpc::{EventFrame, HostEventWire},
    settings::RemoteSettings,
};
use chrono::Utc;
use futures_util::{FutureExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::Path, sync::Arc, time::Duration};
use tokio::{sync::oneshot, task::JoinHandle};

const FILE: &str = "membership.json";

#[derive(Serialize, Deserialize)]
struct Mirror {
    coordinator_id: String,
    synced_at: String,
    machines: Vec<MemberMachine>,
}

fn read(data: &Path) -> io::Result<Option<Mirror>> {
    coordinator::read(data, FILE)
}

pub(crate) fn machines(data: &Path) -> io::Result<Vec<MemberMachine>> {
    Ok(read(data)?.map(|m| m.machines).unwrap_or_default())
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
    remotes: &BTreeMap<String, RemoteSettings>,
) -> io::Result<Option<Membership>> {
    Ok(read(data)?.map(|m| {
        let coordinator_name = remotes
            .iter()
            .find(|(_, remote)| {
                remote
                    .fingerprint
                    .parse::<Fingerprint>()
                    .is_ok_and(|key| key.id() == m.coordinator_id)
            })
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

pub(crate) async fn resume(context: &Arc<ServerContext>) -> anyhow::Result<()> {
    if let Some(mirror) = read(&context.dirs.data)? {
        anyhow::ensure!(
            !context.config.coordinator,
            "Leave the managed machine list before enabling the coordinator"
        );
        let key = Fingerprint::from_id(&mirror.coordinator_id)?;
        *context.membership.lock().await = Some(start(context.clone(), key, None, None));
    }
    Ok(())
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
    key: Fingerprint,
    client: RemoteClient,
) -> Result<(), ApiError> {
    let data = context.dirs.data.clone();
    tokio::task::spawn_blocking(move || {
        coordinator::write(
            &data,
            FILE,
            &Mirror {
                coordinator_id: key.id(),
                synced_at: Utc::now().to_rfc3339(),
                machines: Vec::new(),
            },
        )
    })
    .await??;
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
    let key = Fingerprint::from_id(&mirror.coordinator_id)
        .map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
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
    let removed = tokio::fs::remove_file(context.dirs.data.join(FILE)).await;
    match removed {
        Ok(()) => {
            let mut removed: Vec<_> = mirror.machines.into_iter().map(|m| m.id).collect();
            if !removed.contains(&mirror.coordinator_id) {
                removed.push(mirror.coordinator_id);
            }
            invalidate(context, removed).await;
        }
        Err(error) => {
            *slot = Some(start(context.clone(), key, None, None));
            return Err(error.into());
        }
    }
    Ok(())
}

async fn connect(context: &ServerContext, key: Fingerprint) -> anyhow::Result<RemoteClient> {
    let address = relay::machine_address(context, key)
        .await
        .map_err(anyhow::Error::msg)?;
    Ok(relay::dial(context, &address, key).await?)
}

fn start(
    context: Arc<ServerContext>,
    key: Fingerprint,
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
                        Ok(()) => return Some(client),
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
                _ = relay::backoff(&mut delay) => {},
            }
        }
    });
    Worker { stop, task }
}

async fn follow(
    context: &ServerContext,
    key: Fingerprint,
    client: &RemoteClient,
    stopped: &mut oneshot::Receiver<()>,
    first: &mut Option<oneshot::Sender<()>>,
    delay: &mut u64,
) -> anyhow::Result<()> {
    let config = &context.config;
    let reachable = (!config.bound.ip().to_canonical().is_loopback()).then(|| {
        match &config.advertise_address {
            Some(address) => Reachable::Address(address.clone()),
            None => Reachable::Port(config.bound.port()),
        }
    });
    let events = tokio::select! {
        _ = &mut *stopped => return Ok(()),
        events = client.events() => events?,
    };
    let events = events.filter(|frame| {
        std::future::ready(matches!(
            frame,
            Err(_)
                | Ok(EventFrame::Host {
                    host: None,
                    event: HostEventWire::MachinesChanged(())
                })
        ))
    });
    tokio::pin!(events);
    loop {
        let machines = tokio::select! {
            _ = &mut *stopped => return Ok(()),
            result = client.machines_sync(reachable.clone()) => result?,
        };
        let dirs = context.dirs.clone();
        let removed = tokio::task::spawn_blocking(move || replace(&dirs, key, machines)).await??;
        invalidate(context, removed).await;
        *delay = 1;
        if let Some(ready) = first.take() {
            let _ = ready.send(());
        }
        // The pinned stream buffers changes during the request and disk write.
        // Drain that burst into exactly one follow-up, never concurrent syncs.
        let event = tokio::select! {
            _ = &mut *stopped => return Ok(()),
            event = events.next() => event,
        };
        event
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("events stream closed"))?;
        while let Some(event) = events.next().now_or_never() {
            event
                .transpose()?
                .ok_or_else(|| anyhow::anyhow!("events stream closed"))?;
        }
    }
}

fn replace(
    dirs: &HostDirs,
    key: Fingerprint,
    machines: Vec<MemberMachine>,
) -> io::Result<Vec<String>> {
    let previous = self::machines(&dirs.data)?;
    let mirror = Mirror {
        coordinator_id: key.id(),
        synced_at: Utc::now().to_rfc3339(),
        machines,
    };
    coordinator::write(&dirs.data, FILE, &mirror)?;
    Ok(previous
        .into_iter()
        .filter(|m| !mirror.machines.iter().any(|new| new.id == m.id))
        .map(|m| m.id)
        .collect())
}

async fn invalidate(context: &ServerContext, removed: Vec<String>) {
    for id in removed {
        let Ok(key) = Fingerprint::from_id(&id) else {
            continue;
        };
        let dirs = context.dirs.clone();
        let extra = context.authorized_keys_file.clone();
        if !tokio::task::spawn_blocking(move || {
            auth::is_authorized(&dirs.config, &dirs.data, key, extra.as_deref())
        })
        .await
        .unwrap_or(false)
        {
            let _ = context.revoked.send(key);
        }
        if relay::machine_address(context, key).await.is_err() {
            relay::close_machine(context, &id).await;
        }
    }
    context.machines_changed();
}
