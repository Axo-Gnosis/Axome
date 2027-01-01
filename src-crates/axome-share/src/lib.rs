//! Standalone, unprivileged Axome artifact hosting daemon.

pub mod auth;
pub mod config;
pub mod crypto;
pub mod http;
pub mod iroh_control;
pub mod mirror;
pub mod store;

use anyhow::ensure;
use axome_client::{
    relay::resolve_relays,
    transport::{direct_addresses, Endpoint},
    MachineId,
};
use axome_protocol::{
    pairing::{valid_address, valid_domain},
    server_config::SharedRelay,
};
use config::{identity, validate, ShareConfig, ShareDirs};
use crypto::CookieSigner;
use http::{router, HttpState};
use iroh_control::{bind_endpoint, serve, ControlContext};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use store::ShareStore;
use tokio::{
    net::TcpListener,
    sync::{watch, Notify},
    task::JoinHandle,
};

const GC_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Build the ordered, deduplicated list of `host:port` hints advertised in a pairing link.
pub fn build_pair_link_addresses(
    default_port: u16,
    explicit_host: Option<&str>,
    advertise_address: Option<&str>,
    live_addrs: Vec<String>,
) -> anyhow::Result<Vec<String>> {
    let mut addresses = Vec::new();
    if let Some(host) = explicit_host {
        let formatted = if host.contains(':') {
            host.to_owned()
        } else {
            format!("{host}:{default_port}")
        };
        ensure!(
            valid_address(&formatted),
            "invalid pairing host: {formatted}"
        );
        addresses.push(formatted);
    }
    if let Some(adv) = advertise_address {
        if !addresses.iter().any(|existing| existing == adv) {
            addresses.push(adv.to_owned());
        }
    }
    for addr in live_addrs {
        if !addresses.contains(&addr) {
            addresses.push(addr);
        }
    }
    Ok(addresses)
}

/// Handle to a running `axome-share` daemon instance (used by both the CLI
/// binary and in-process integration tests).
pub struct RunningShareDaemon {
    machine_id: MachineId,
    config_dir: std::path::PathBuf,
    base_domain: String,
    advertise_address: Option<String>,
    relays: Vec<SharedRelay>,
    http_addr: SocketAddr,
    endpoint: Endpoint,
    shutdown_tx: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl RunningShareDaemon {
    pub fn machine_id(&self) -> MachineId {
        self.machine_id
    }

    pub fn iroh_addrs(&self) -> Vec<String> {
        let mut addrs = Vec::new();
        if let Some(adv) = &self.advertise_address {
            addrs.push(adv.clone());
        }
        for addr in direct_addresses(&self.endpoint) {
            if !addrs.contains(&addr) {
                addrs.push(addr);
            }
        }
        addrs
    }

    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Issue a fresh single-use 10-minute pairing token and return its `axome-pair://` link.
    pub fn create_pair_link(&self, host: Option<&str>) -> anyhow::Result<String> {
        let port = self
            .endpoint
            .bound_sockets()
            .first()
            .map(|s| s.port())
            .unwrap_or(0);
        let addresses = build_pair_link_addresses(
            port,
            host,
            self.advertise_address.as_deref(),
            direct_addresses(&self.endpoint),
        )?;
        let token = auth::write_pairing_token(&self.config_dir)?;
        Ok(auth::format_pair_link(
            self.machine_id,
            &token,
            &self.base_domain,
            addresses,
            self.relays.clone(),
        ))
    }

    /// Signal all background loops to stop and wait for clean shutdown.
    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        self.endpoint.close().await;
        for task in self.tasks {
            let _ = task.await;
        }
    }
}

/// Start the public HTTP server, `SHARE_ALPN` iroh control plane, coordinator
/// publisher mirror, and periodic GC task.
pub async fn start_daemon(
    dirs: ShareDirs,
    config: ShareConfig,
) -> anyhow::Result<RunningShareDaemon> {
    validate(&config)?;
    ensure!(
        !config.base_domain.is_empty() && valid_domain(&config.base_domain),
        "baseDomain must be configured to a valid domain name"
    );

    let relays = resolve_relays(&config.relays)?;
    let identity = identity(&dirs.config, &config)?;
    let machine_id = identity.id();

    let store = Arc::new(ShareStore::open(
        &dirs.data,
        config.base_domain.clone(),
        config.limits.clone(),
    )?);
    let cookies = CookieSigner::load_or_create(&dirs.data)?;

    let (endpoint, pins) =
        bind_endpoint(&identity, config.listen, config.port_mapping, &relays).await?;

    let listener = TcpListener::bind(config.http_listen).await?;
    let http_addr = listener.local_addr()?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let gc_notify = Arc::new(Notify::new());

    let initial_coordinator = match config.coordinator.as_ref() {
        Some(spec) => Some(spec.resolve()?),
        None => auth::read_coordinator_spec(&dirs.data)?,
    };

    let (mirror, mirror_task) = mirror::spawn(
        dirs.data.clone(),
        endpoint.clone(),
        pins,
        relays.clone(),
        initial_coordinator,
        shutdown_rx.clone(),
    );

    let control_ctx = Arc::new(ControlContext::new(
        machine_id,
        dirs.config.clone(),
        dirs.data.clone(),
        config.authorized_keys_file.clone(),
        Arc::clone(&store),
        mirror.clone(),
        Arc::clone(&gc_notify),
    ));
    let iroh_task = tokio::spawn(serve(endpoint.clone(), control_ctx, shutdown_rx.clone()));

    let http_app = router(HttpState::new(
        Arc::clone(&store),
        cookies,
        config.trusted_proxies.clone(),
    ));
    let mut http_shutdown = shutdown_rx.clone();
    let http_task = tokio::spawn(async move {
        let server = axum::serve(
            listener,
            http_app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = http_shutdown.changed().await;
        });
        if let Err(error) = server.await {
            tracing::error!(%error, "HTTP server exited with error");
        }
    });

    let gc_store = Arc::clone(&store);
    let gc_wake = Arc::clone(&gc_notify);
    let mut gc_shutdown = shutdown_rx;
    let gc_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(GC_INTERVAL);
        interval.tick().await;
        loop {
            tokio::select! {
                _ = gc_shutdown.changed() => break,
                _ = interval.tick() => {}
                _ = gc_wake.notified() => {}
            }
            let store = Arc::clone(&gc_store);
            match tokio::task::spawn_blocking(move || store.gc()).await {
                Ok(Ok(report)) => {
                    if report.expired_artifacts > 0
                        || report.removed_blobs > 0
                        || report.removed_staged > 0
                    {
                        tracing::info!(
                            expired = report.expired_artifacts,
                            blobs = report.removed_blobs,
                            staged = report.removed_staged,
                            "gc completed"
                        );
                    }
                }
                Ok(Err(error)) => tracing::warn!(?error, "gc failed"),
                Err(error) => tracing::warn!(%error, "gc task panicked"),
            }
        }
    });

    Ok(RunningShareDaemon {
        machine_id,
        config_dir: dirs.config,
        base_domain: config.base_domain,
        advertise_address: config.advertise_address,
        relays,
        http_addr,
        endpoint,
        shutdown_tx,
        tasks: vec![mirror_task, iroh_task, http_task, gc_task],
    })
}
