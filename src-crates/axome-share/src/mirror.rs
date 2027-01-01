//! Outbound coordinator mirror that keeps `data_dir/publishers.json` synced
//! with `Request::SharePublishersSync` and `HostEventWire::MachinesChanged`.

use crate::{auth, config::validate_coordinator_spec};
use axome_client::{
    parse_id,
    relay::{build_iroh_relay_config, Pins},
    transport::{Endpoint, EndpointAddr},
    wire::{read_frame, read_frame_with_limit},
    Client, ClientError, MachineId,
};
use axome_protocol::{
    rpc::{EventFrame, HostEventWire, Open, WireError, MAX_REQUEST_FRAME_BYTES},
    server_config::SharedRelay,
    share::CoordinatorMirrorSpec,
};
use iroh::{RelayUrl, TransportAddr};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::lookup_host,
    sync::watch,
    task::JoinHandle,
    time::{sleep, timeout},
};

const SYNC_TIMEOUT: Duration = Duration::from_secs(30);
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const UNAUTHORIZED_BACKOFF: Duration = Duration::from_secs(30);

/// Handle allowing pairing requests to install or replace the coordinator mirror dynamically.
#[derive(Clone)]
pub struct MirrorHandle {
    tx: watch::Sender<Option<CoordinatorMirrorSpec>>,
}

impl MirrorHandle {
    pub fn set(&self, spec: Option<CoordinatorMirrorSpec>) {
        let _ = self.tx.send(spec);
    }
}

/// Spawn the background coordinator publisher mirror loop.
pub fn spawn(
    data_dir: PathBuf,
    endpoint: Endpoint,
    pins: Pins,
    config_relays: Vec<SharedRelay>,
    initial: Option<CoordinatorMirrorSpec>,
    shutdown: watch::Receiver<bool>,
) -> (MirrorHandle, JoinHandle<()>) {
    let (tx, rx) = watch::channel(initial);
    let mut config_tokens = HashMap::new();
    let mut token_relays = HashSet::new();
    for relay in &config_relays {
        if let Some(token) = &relay.token {
            if let Ok((parsed, _)) = build_iroh_relay_config(relay) {
                config_tokens.insert(parsed.url.clone(), token.clone());
                token_relays.insert(parsed.url);
            }
        }
    }

    let worker = MirrorWorker {
        data_dir,
        endpoint,
        pins,
        config_tokens,
        token_relays,
        rx,
        shutdown,
    };
    let task = tokio::spawn(worker.run());
    (MirrorHandle { tx }, task)
}

enum FollowExit {
    Shutdown,
    SpecChanged,
    Unauthorized,
    Disconnected(anyhow::Error),
}

struct MirrorWorker {
    data_dir: PathBuf,
    endpoint: Endpoint,
    pins: Pins,
    config_tokens: HashMap<RelayUrl, String>,
    token_relays: HashSet<RelayUrl>,
    rx: watch::Receiver<Option<CoordinatorMirrorSpec>>,
    shutdown: watch::Receiver<bool>,
}

impl MirrorWorker {
    async fn run(mut self) {
        let mut backoff = INITIAL_BACKOFF;
        loop {
            if *self.shutdown.borrow() {
                break;
            }
            let spec = self.rx.borrow_and_update().clone();
            let Some(spec) = spec else {
                if !self.wait_for_spec_change().await {
                    break;
                }
                backoff = INITIAL_BACKOFF;
                continue;
            };

            if let Err(error) = validate_coordinator_spec(&spec) {
                tracing::warn!(%error, "ignoring invalid coordinator mirror spec");
                if !self.wait_for_spec_change().await {
                    break;
                }
                backoff = INITIAL_BACKOFF;
                continue;
            }

            let delay = match self.follow_coordinator(&spec).await {
                FollowExit::Shutdown => break,
                FollowExit::SpecChanged => {
                    backoff = INITIAL_BACKOFF;
                    continue;
                }
                FollowExit::Unauthorized => UNAUTHORIZED_BACKOFF,
                FollowExit::Disconnected(error) => {
                    tracing::warn!(%error, coordinator = %spec.id, "coordinator publisher mirror disconnected");
                    let wait = backoff;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    wait
                }
            };

            match self.wait_next(sleep(delay)).await {
                Ok(()) => {}
                Err(FollowExit::SpecChanged) => backoff = INITIAL_BACKOFF,
                Err(_) => break,
            }
        }
    }

    async fn wait_for_spec_change(&mut self) -> bool {
        tokio::select! {
            _ = self.shutdown.changed() => false,
            changed = self.rx.changed() => changed.is_ok(),
        }
    }

    async fn wait_next<T>(&mut self, fut: impl Future<Output = T>) -> Result<T, FollowExit> {
        tokio::select! {
            _ = self.shutdown.changed() => Err(FollowExit::Shutdown),
            changed = self.rx.changed() => {
                if changed.is_err() {
                    Err(FollowExit::Shutdown)
                } else {
                    Err(FollowExit::SpecChanged)
                }
            }
            value = fut => Ok(value),
        }
    }

    async fn follow_coordinator(&mut self, spec: &CoordinatorMirrorSpec) -> FollowExit {
        let coordinator_id = match parse_id(&spec.id) {
            Ok(id) => id,
            Err(error) => return FollowExit::Disconnected(error.into()),
        };

        let addr = match self.resolve_coordinator_addr(coordinator_id, spec).await {
            Ok(addr) => addr,
            Err(error) => return FollowExit::Disconnected(error),
        };

        let endpoint = self.endpoint.clone();
        let client = match self.wait_next(Client::connect(&endpoint, addr)).await {
            Ok(Ok(client)) => client,
            Ok(Err(error)) => return FollowExit::Disconnected(error.into()),
            Err(exit) => return exit,
        };

        let exit = self.follow_connected(&client).await;
        client.close();
        exit
    }

    async fn follow_connected(&mut self, client: &Client) -> FollowExit {
        // Sync before subscribing: an unauthorized peer fails immediately here.
        if let Some(exit) = self.sync_once(client).await {
            return exit;
        }

        let subscribe = timeout(SYNC_TIMEOUT, async {
            let (send, mut recv) = client.open_stream(None, Open::Events).await?;
            read_frame_with_limit::<Result<(), WireError>>(&mut recv, MAX_REQUEST_FRAME_BYTES)
                .await?
                .map_err(ClientError::Wire)?;
            Ok::<_, ClientError>((send, recv))
        });
        let mut recv = match self.wait_next(subscribe).await {
            Ok(Ok(Ok((_send, recv)))) => recv,
            Ok(Ok(Err(ClientError::Wire(WireError::Unauthorized { message })))) => {
                self.clear_on_unauthorized(&message).await;
                return FollowExit::Unauthorized;
            }
            Ok(Ok(Err(error))) => return FollowExit::Disconnected(error.into()),
            Ok(Err(_)) => {
                return FollowExit::Disconnected(anyhow::anyhow!(
                    "coordinator events subscribe timed out"
                ))
            }
            Err(exit) => return exit,
        };

        // Re-sync after subscribing to catch changes that occurred between the first sync and open.
        if let Some(exit) = self.sync_once(client).await {
            return exit;
        }

        loop {
            let frame = match self.wait_next(read_frame::<EventFrame>(&mut recv)).await {
                Ok(Ok(frame)) => frame,
                Ok(Err(error)) => return FollowExit::Disconnected(error.into()),
                Err(exit) => return exit,
            };
            let needs_sync = matches!(
                frame,
                EventFrame::Resync
                    | EventFrame::Host {
                        host: None,
                        event: HostEventWire::MachinesChanged(())
                    }
            );
            if needs_sync {
                if let Some(exit) = self.sync_once(client).await {
                    return exit;
                }
            }
        }
    }

    async fn sync_once(&mut self, client: &Client) -> Option<FollowExit> {
        let reply = match self
            .wait_next(timeout(SYNC_TIMEOUT, client.share_publishers_sync()))
            .await
        {
            Ok(Ok(Ok(list))) => list,
            Ok(Ok(Err(ClientError::Wire(WireError::Unauthorized { message })))) => {
                self.clear_on_unauthorized(&message).await;
                return Some(FollowExit::Unauthorized);
            }
            Ok(Ok(Err(error))) => return Some(FollowExit::Disconnected(error.into())),
            Ok(Err(_)) => {
                return Some(FollowExit::Disconnected(anyhow::anyhow!(
                    "coordinator publisher sync timed out"
                )))
            }
            Err(exit) => return Some(exit),
        };

        let valid: Vec<String> = reply
            .into_iter()
            .filter(|id| match parse_id(id) {
                Ok(_) => true,
                Err(error) => {
                    tracing::warn!(%id, %error, "ignoring invalid publisher id from coordinator");
                    false
                }
            })
            .collect();
        let count = valid.len();
        let dir = self.data_dir.clone();
        let write_res =
            tokio::task::spawn_blocking(move || auth::write_publishers(&dir, &valid)).await;
        match write_res {
            Ok(Ok(())) => {
                tracing::debug!(count, "synced authorized publishers from coordinator");
                None
            }
            Ok(Err(error)) => Some(FollowExit::Disconnected(
                anyhow::Error::from(error).context("write mirrored publishers"),
            )),
            Err(error) => Some(FollowExit::Disconnected(
                anyhow::Error::from(error).context("write mirrored publishers task panicked"),
            )),
        }
    }

    async fn clear_on_unauthorized(&self, message: &str) {
        tracing::warn!(%message, "coordinator rejected publisher mirror; clearing mirrored publishers");
        let dir = self.data_dir.clone();
        match tokio::task::spawn_blocking(move || auth::clear_publishers(&dir)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "failed to clear mirrored publishers"),
            Err(error) => tracing::warn!(%error, "clear mirrored publishers task panicked"),
        }
    }

    async fn resolve_coordinator_addr(
        &mut self,
        coordinator_id: MachineId,
        spec: &CoordinatorMirrorSpec,
    ) -> anyhow::Result<EndpointAddr> {
        let mut prepared = Vec::new();
        let mut new_pins: HashMap<String, HashSet<[u8; 32]>> = HashMap::new();
        for relay in &spec.relays {
            let (parsed, mut cfg) = build_iroh_relay_config(relay)?;
            let mut has_token = relay.token.is_some();
            if !has_token {
                if let Some(token) = self.config_tokens.get(&parsed.url) {
                    cfg = cfg.with_auth_token(token.clone());
                    has_token = true;
                }
            }
            parsed.record_pin(&mut new_pins);
            prepared.push((parsed.url, has_token, cfg));
        }
        if !new_pins.is_empty() {
            let mut guard = self.pins.write();
            for (host, digests) in new_pins {
                guard.entry(host).or_default().extend(digests);
            }
        }
        let mut transport_addrs = Vec::new();
        for (url, has_token, cfg) in prepared {
            // Never overwrite an existing token-bearing relay entry with a tokenless one.
            if has_token {
                self.token_relays.insert(url.clone());
                self.endpoint.insert_relay(url.clone(), Arc::new(cfg)).await;
            } else if !self.token_relays.contains(&url) {
                self.endpoint.insert_relay(url.clone(), Arc::new(cfg)).await;
            }
            transport_addrs.push(TransportAddr::Relay(url));
        }
        for hint in &spec.addresses {
            if let Ok(Ok(addrs)) = timeout(Duration::from_secs(3), lookup_host(hint)).await {
                for addr in addrs {
                    transport_addrs.push(TransportAddr::Ip(addr));
                }
            }
        }
        Ok(EndpointAddr::from_parts(coordinator_id, transport_addrs))
    }
}
