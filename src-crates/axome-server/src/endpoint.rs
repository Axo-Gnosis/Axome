//! The service's iroh endpoint for other machines: relays and relay certificate
//! trust.

use axome_client::{
    relay::{build_iroh_relay_config, ca_tls_config, parse_relay, Pins},
    transport::{builder, direct_addresses, Endpoint, EndpointAddr},
    ClientError, Identity, MachineId,
};
use axome_protocol::server_config::SharedRelay;
use futures_util::future::join_all;
use iroh::{
    endpoint::{BindError, PortmapperConfig},
    RelayMap, RelayMode, RelayUrl, TransportAddr, Watcher,
};
use parking_lot::RwLock;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io,
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::lookup_host,
    sync::Mutex,
    time::{sleep, timeout, Instant},
};

pub struct NetworkOptions {
    pub listen: Option<SocketAddr>,
    pub port_mapping: bool,
}

/// The endpoint a service uses for other machines.
pub struct Network {
    endpoint: Endpoint,
    pins: Pins,
    /// Configured / coordinator-managed fleet relays shown in `home_relays()`.
    relays: RwLock<BTreeMap<RelayUrl, SharedRelay>>,
    /// Relays installed for paired share hosts; tracked separately so `set_relays`
    /// never wipes their TLS pins and `home_relays()` only reports fleet relays.
    extra_relays: RwLock<BTreeMap<RelayUrl, SharedRelay>>,
    relay_edit: Mutex<()>,
}

impl Network {
    /// A port the previous endpoint just released may still be held for a
    /// moment, so a bind that finds it in use retries briefly.
    pub async fn bind(identity: &Identity, options: NetworkOptions) -> Result<Self, ClientError> {
        let pins = Pins::default();
        let until = Instant::now() + Duration::from_secs(2);
        let endpoint = loop {
            match Self::bind_once(identity, &options, &pins).await? {
                Ok(endpoint) => break endpoint,
                Err(BindError::Sockets { source, .. })
                    if source.kind() == io::ErrorKind::AddrInUse && Instant::now() < until =>
                {
                    sleep(Duration::from_millis(100)).await
                }
                Err(error) => {
                    return Err(ClientError::Transport(format!(
                        "bind network endpoint: {error:#}"
                    )))
                }
            }
        };
        Ok(Self {
            endpoint,
            pins,
            relays: RwLock::default(),
            extra_relays: RwLock::default(),
            relay_edit: Mutex::new(()),
        })
    }

    async fn bind_once(
        identity: &Identity,
        options: &NetworkOptions,
        pins: &Pins,
    ) -> Result<Result<Endpoint, BindError>, ClientError> {
        let tls = ca_tls_config(pins.clone());
        let mut builder = builder(identity, options.listen.is_some())
            .relay_mode(RelayMode::Custom(RelayMap::empty()))
            .portmapper_config(if options.port_mapping {
                PortmapperConfig::default()
            } else {
                PortmapperConfig::Disabled
            })
            .ca_tls_config(tls);
        if let Some(addr) = options.listen {
            if !addr.ip().is_unspecified() {
                builder = builder.clear_ip_transports();
            }
            builder = builder.bind_addr(addr).map_err(|error| {
                ClientError::Transport(format!("configure listen address: {error}"))
            })?;
        }
        Ok(builder.bind().await)
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Validate the whole replacement before changing any live relay or certificate trust.
    pub async fn set_relays(&self, relays: &[SharedRelay]) -> Result<(), ClientError> {
        let next = parse_relay_map(relays)?;
        let _edit = self.relay_edit.lock().await;
        let old_home = std::mem::replace(&mut *self.relays.write(), next);
        let extra = self.extra_relays.read().clone();
        self.apply_union_locked(&old_home, &extra, &extra).await;
        Ok(())
    }

    pub fn home_relays(&self) -> Vec<(String, bool, Option<String>)> {
        let relays = self.relays.read();
        self.endpoint
            .home_relay_status()
            .get()
            .into_iter()
            .filter_map(|status| {
                // Only report configured/fleet relays, never share-host-only extra relays.
                let relay = relays.get(status.url())?;
                Some((
                    relay.url.clone(),
                    status.is_connected(),
                    status.last_error().map(ToString::to_string),
                ))
            })
            .collect()
    }

    pub async fn relay_status_changed(&self) {
        let mut status = self.endpoint.home_relay_status();
        status.get();
        let _ = status.updated().await;
    }

    pub fn direct_addresses(&self) -> Vec<String> {
        direct_addresses(&self.endpoint)
    }

    pub async fn addresses_changed(&self) {
        let mut addresses = self.endpoint.watch_addr();
        addresses.get();
        let _ = addresses.updated().await;
    }

    /// Add relays and pins for a paired share host without replacing the
    /// endpoint's home relays.
    pub async fn ensure_relays(&self, relays: &[SharedRelay]) -> Result<(), ClientError> {
        if relays.is_empty() {
            return Ok(());
        }
        let added = parse_relay_map_dedup(relays)?;
        let _edit = self.relay_edit.lock().await;
        let old_extra = self.extra_relays.read().clone();
        let mut next_extra = old_extra.clone();
        for (url, relay) in added {
            next_extra.insert(url, relay);
        }
        *self.extra_relays.write() = next_extra.clone();
        let home = self.relays.read().clone();
        self.apply_union_locked(&home, &old_extra, &next_extra)
            .await;
        Ok(())
    }

    /// Replace the set of share-host extra relays, pruning stale relays and pins.
    pub async fn sync_extra_relays(&self, relays: &[SharedRelay]) -> Result<(), ClientError> {
        let next_extra = parse_relay_map_dedup(relays)?;
        let _edit = self.relay_edit.lock().await;
        let old_extra = std::mem::replace(&mut *self.extra_relays.write(), next_extra.clone());
        let home = self.relays.read().clone();
        self.apply_union_locked(&home, &old_extra, &next_extra)
            .await;
        Ok(())
    }

    async fn apply_union_locked(
        &self,
        old_home: &BTreeMap<RelayUrl, SharedRelay>,
        old_extra: &BTreeMap<RelayUrl, SharedRelay>,
        next_extra: &BTreeMap<RelayUrl, SharedRelay>,
    ) {
        let home = self.relays.read().clone();
        let mut old_union: BTreeMap<RelayUrl, SharedRelay> = old_extra.clone();
        for (url, relay) in old_home {
            old_union.insert(url.clone(), relay.clone());
        }
        let mut next_union: BTreeMap<RelayUrl, SharedRelay> = next_extra.clone();
        for (url, relay) in &home {
            next_union.insert(url.clone(), relay.clone());
        }

        let mut pins = HashMap::<String, HashSet<[u8; 32]>>::new();
        let mut configs = Vec::with_capacity(next_union.len());
        for (url, relay) in &next_union {
            let Ok((parsed, config)) = build_iroh_relay_config(relay) else {
                continue;
            };
            parsed.record_pin(&mut pins);
            configs.push((url.clone(), relay, config));
        }
        *self.pins.write() = pins;

        for (url, relay, config) in configs {
            if old_union.get(&url) == Some(relay) {
                continue;
            }
            self.endpoint.insert_relay(url, Arc::new(config)).await;
        }
        for url in old_union
            .keys()
            .filter(|url| !next_union.contains_key(*url))
        {
            self.endpoint.remove_relay(url).await;
        }
    }

    pub async fn address_of(&self, id: MachineId, hints: &[String]) -> EndpointAddr {
        self.address_of_with_relays(id, hints, &[]).await
    }

    pub async fn address_of_with_relays(
        &self,
        id: MachineId,
        hints: &[String],
        extra_relays: &[SharedRelay],
    ) -> EndpointAddr {
        let resolved = join_all(hints.iter().map(|hint| async move {
            timeout(Duration::from_secs(3), lookup_host(hint))
                .await
                .ok()?
                .ok()
        }))
        .await;
        let ips = resolved
            .into_iter()
            .flatten()
            .flatten()
            .map(TransportAddr::Ip);
        let extra = extra_relays
            .iter()
            .filter_map(|r| parse_relay(&r.url, r.pin.as_deref(), r.quic_port).ok())
            .map(|p| p.url);
        let relays = self.relays.read();
        let mut relay_urls: BTreeSet<RelayUrl> = relays.keys().cloned().collect();
        relay_urls.extend(extra);
        EndpointAddr::from_parts(
            id,
            relay_urls.into_iter().map(TransportAddr::Relay).chain(ips),
        )
    }

    #[cfg(test)]
    pub(crate) fn extra_relay_urls(&self) -> Vec<RelayUrl> {
        self.extra_relays.read().keys().cloned().collect()
    }

    #[cfg(test)]
    pub(crate) fn pinned_hosts(&self) -> Vec<String> {
        self.pins.read().keys().cloned().collect()
    }
}

enum DuplicateRelay {
    Reject,
    KeepFirst,
}

fn build_relay_map(
    relays: &[SharedRelay],
    on_duplicate: DuplicateRelay,
) -> Result<BTreeMap<RelayUrl, SharedRelay>, ClientError> {
    let mut next = BTreeMap::new();
    for relay in relays {
        let parsed = parse_relay(&relay.url, relay.pin.as_deref(), relay.quic_port)
            .map_err(|error| ClientError::Transport(format!("invalid relay: {error}")))?;
        match on_duplicate {
            DuplicateRelay::Reject => {
                if next.insert(parsed.url, relay.clone()).is_some() {
                    return Err(ClientError::Transport(
                        "invalid relay: duplicate URL".into(),
                    ));
                }
            }
            DuplicateRelay::KeepFirst => {
                next.entry(parsed.url).or_insert_with(|| relay.clone());
            }
        }
    }
    Ok(next)
}

fn parse_relay_map(relays: &[SharedRelay]) -> Result<BTreeMap<RelayUrl, SharedRelay>, ClientError> {
    build_relay_map(relays, DuplicateRelay::Reject)
}

fn parse_relay_map_dedup(
    relays: &[SharedRelay],
) -> Result<BTreeMap<RelayUrl, SharedRelay>, ClientError> {
    build_relay_map(relays, DuplicateRelay::KeepFirst)
}
