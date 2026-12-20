use crate::{
    config, dispatch, events,
    instance::{private_dir, Instance},
    open::serve_open,
    route::{self, Destination},
    session::{cleanup_session, Client, Session},
    stream::{StreamReader, StreamWriter},
    web::{self, WebHeartbeat},
};
use anyhow::Context;
use axome_client::{
    client::QUIT_CLOSE_CODE,
    transport::{loopback_endpoint, Connection, Endpoint, RecvStream, SendStream},
    wire::{read_frame_with_limit, write_frame},
    Identity, MachineId,
};
use axome_core::{Host, HostDirs, HostOptions};
use axome_protocol::local::LOCAL_CLIENT_STEM;
use axome_protocol::rpc::{
    Open, Response, Routed, WireError, MAX_FRAME_BYTES, MAX_REQUEST_FRAME_BYTES,
};
use std::{
    fs, io,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    sync::{broadcast, watch, Mutex},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const UNAUTHORIZED_ACK_TIMEOUT: Duration = Duration::from_secs(2);
const HOST_EVENT_CAPACITY: usize = 1024;

pub struct ServeOptions {
    pub dirs: HostDirs,
    /// Defaults to `<dirs.config>/server.jsonc`.
    pub config_file: Option<PathBuf>,
    /// Accept other machines on this address, whatever the config says.
    pub listen: Option<SocketAddr>,
    /// Tray launcher. Defaults to `axome` on PATH.
    pub desktop_command: Option<PathBuf>,
    /// Frontend used when the config sets no `web.assetsDir`.
    pub web_assets_dir: Option<PathBuf>,
    pub bun: Option<PathBuf>,
    /// Liveness timing of web control sockets.
    pub web_heartbeat: WebHeartbeat,
}

pub struct ServerHandle {
    pub local_addr: SocketAddr,
    pub web_addr: Option<SocketAddr>,
    pub network_addr: Option<SocketAddr>,
    pub id: MachineId,
    quit: Arc<tokio::sync::Notify>,
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
    _instance: Arc<Instance>,
}

impl ServerHandle {
    pub async fn quit_requested(&self) {
        self.quit.notified().await;
    }

    pub async fn closed(&self) {
        self.shutdown.closed().await;
    }

    pub async fn shutdown(mut self) {
        let _ = self.shutdown.send(true);
        if let Err(error) = (&mut self.task).await {
            tracing::error!(%error, "server task failed during shutdown");
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
    }
}

pub async fn serve(options: ServeOptions) -> anyhow::Result<ServerHandle> {
    let config_path = options
        .config_file
        .unwrap_or_else(|| config::default_path(&options.dirs.config));
    let loaded = config::load(&config_path)?;
    let listen = options.listen.unwrap_or(loaded.listen);
    let network = options.listen.is_some() || loaded.network;
    anyhow::ensure!(
        !loaded.coordinator || network,
        "a coordinator must accept other machines (set \"network\": true)"
    );
    let instance = Arc::new(Instance::acquire(&options.dirs)?);
    private_dir(&options.dirs.config)?;
    let transfer = options.dirs.transfer();
    match fs::remove_dir_all(&transfer) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        result => result?,
    }
    private_dir(&transfer)?;
    const DB_FILE: &str = "server.db";
    for suffix in ["", "-wal", "-shm"] {
        let path = options.dirs.data.join(format!("{DB_FILE}{suffix}"));
        match fs::set_permissions(path, fs::Permissions::from_mode(0o600)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    let web = if let Some(web_config) = &loaded.web {
        let assets = config::resolve_web_assets(
            web_config,
            &config_path,
            options.web_assets_dir.as_deref(),
        )?;
        let allowed_origins = web_config
            .allowed_origins
            .iter()
            .map(|origin| {
                web::parse_origin(origin).with_context(|| {
                    format!("web.allowedOrigins entry {origin:?} is not http(s)://host[:port]")
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let listener = tokio::net::TcpListener::bind(web_config.listen)
            .await
            .with_context(|| format!("bind web server to {}", web_config.listen))?;
        Some((listener, assets, allowed_origins, options.web_heartbeat))
    } else {
        None
    };
    let web_addr = web
        .as_ref()
        .map(|(listener, ..)| listener.local_addr())
        .transpose()?;
    let identity = config::identity(&options.dirs.config, &loaded)?;
    let id = identity.id();
    let local_client = Identity::load_or_generate(&options.dirs.data, LOCAL_CLIENT_STEM)?.id();
    let coordinator = crate::membership::resumable(&options.dirs.data, loaded.coordinator)?;

    // Every failure from here on must go through `teardown`.
    let (host_events, _) = broadcast::channel(HOST_EVENT_CAPACITY);
    let (sink, global_settings) = events::host_sink(host_events.clone());
    let mut host_options = HostOptions::new(options.dirs, DB_FILE);
    host_options.bun = options.bun;
    host_options.supervision = loaded.supervision;
    let host = Arc::new(Host::new(host_options, sink)?);
    // Picks up global settings edits with no window open and logs their diagnostics.
    host.watch_settings_paths(None);
    host.chats_sweep();

    let config = config::RunningConfig::new(id, config_path, options.listen, &loaded);
    let context = Arc::new(dispatch::ServerContext::new(
        local_client,
        identity,
        host.dirs.clone(),
        config,
        host_events,
    ));
    tokio::spawn(events::announce_machines(
        Arc::downgrade(&context),
        global_settings,
    ));
    let started = async {
        let network_addr = context
            .network
            .listen(&host, &context, listen, network)
            .await
            .with_context(|| format!("bind for other machines on {listen}"))?;
        let endpoint = loopback_endpoint(&context.identity, true).await?;
        let published = endpoint
            .bound_sockets()
            .first()
            .copied()
            .context("no local socket")
            .and_then(|local_addr| {
                instance.publish(local_addr, id)?;
                Ok(local_addr)
            });
        match published {
            Ok(local_addr) => Ok((endpoint, local_addr, network_addr)),
            Err(error) => {
                endpoint.close().await;
                Err(error)
            }
        }
    }
    .await;
    let (endpoint, local_addr, network_addr) = match started {
        Ok(started) => started,
        Err(error) => {
            teardown(host, &context).await;
            return Err(error);
        }
    };
    if let Some(coordinator) = coordinator {
        crate::membership::resume(&context, coordinator).await;
    }
    let (shutdown, shutdown_rx) = watch::channel(false);
    let quit = Arc::clone(&context.quit);
    let tray = loaded.tray.then(|| {
        tokio::spawn(crate::tray::run(
            options.desktop_command.unwrap_or_else(|| "axome".into()),
            Arc::clone(&host),
            Arc::clone(&context),
            shutdown_rx.clone(),
        ))
    });
    let task = tokio::spawn(supervise(
        Arc::clone(&instance),
        endpoint,
        web,
        host,
        context,
        shutdown.clone(),
        shutdown_rx,
        tray,
    ));

    Ok(ServerHandle {
        local_addr,
        web_addr,
        network_addr,
        id,
        quit,
        shutdown,
        task,
        _instance: instance,
    })
}

async fn supervise(
    // A dropped handle still has to drain the host before another service can start.
    _instance: Arc<Instance>,
    endpoint: Endpoint,
    web_listener: Option<(
        tokio::net::TcpListener,
        PathBuf,
        Vec<web::Origin>,
        WebHeartbeat,
    )>,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    stop: watch::Sender<bool>,
    shutdown: watch::Receiver<bool>,
    tray: Option<JoinHandle<()>>,
) {
    let mut quic = tokio::spawn(run_server(
        endpoint,
        true,
        Arc::clone(&host),
        Arc::clone(&context),
        shutdown.clone(),
    ));
    if let Some((listener, assets, allowed_origins, heartbeat)) = web_listener {
        let mut web = tokio::spawn(web::run(
            listener,
            assets,
            web::WebState::new(
                Arc::clone(&host),
                Arc::clone(&context),
                allowed_origins,
                heartbeat,
            ),
            stop.clone(),
            shutdown,
        ));
        tokio::select! {
            result = &mut quic => {
                if let Err(error) = result { tracing::error!(%error, "QUIC listener failed"); }
                let _ = stop.send(true);
                if let Err(error) = web.await { tracing::error!(%error, "web listener failed"); }
            }
            result = &mut web => {
                if let Err(error) = result { tracing::error!(%error, "web listener failed"); }
                let _ = stop.send(true);
                if let Err(error) = quic.await { tracing::error!(%error, "QUIC listener failed"); }
            }
        }
    } else if let Err(error) = quic.await {
        tracing::error!(%error, "QUIC listener failed");
    }
    if let Some(tray) = tray {
        let _ = stop.send(true);
        if let Err(error) = tray.await {
            tracing::error!(%error, "tray task failed");
        }
    }
    teardown(host, &context).await;
}

/// The membership worker dials through the network, so it stops first; the
/// network is then fenced so nothing binds again, and the engine goes last.
async fn teardown(host: Arc<Host>, context: &dispatch::ServerContext) {
    crate::membership::stop(context).await;
    context.network.stop().await;
    let admission = Arc::clone(&host.admission).write_owned().await;
    if let Err(error) = tokio::task::spawn_blocking(move || {
        let _admission = admission;
        host.shutdown()
    })
    .await
    {
        tracing::error!(%error, "host shutdown task failed");
    }
}

pub(crate) async fn run_server(
    endpoint: Endpoint,
    local: bool,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut connections = JoinSet::new();

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else {
                    break;
                };
                let budget = if local { &context.local_connections } else { &context.remote_connections };
                let Ok(permit) = Arc::clone(budget).try_acquire_owned() else {
                    incoming.refuse();
                    continue;
                };
                let host = Arc::clone(&host);
                let context = Arc::clone(&context);
                let mut shutdown = shutdown.clone();
                connections.spawn(async move {
                    let _permit = permit;
                    let connecting = match incoming.accept() {
                        Ok(connecting) => connecting,
                        Err(error) => {
                            tracing::warn!(%error, "failed to accept QUIC connection");
                            return;
                        }
                    };
                    let handshake = tokio::select! {
                        _ = shutdown.changed() => return,
                        result = timeout(HANDSHAKE_TIMEOUT, connecting) => result,
                    };
                    match handshake {
                        Ok(Ok(connection)) => run_connection(connection, local, host, context, shutdown).await,
                        Ok(Err(error)) => tracing::warn!(%error, "QUIC handshake failed"),
                        Err(_) => tracing::warn!("QUIC handshake timed out"),
                    }
                });
            }
            Some(result) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = result {
                    tracing::error!(%error, "connection task failed");
                }
            }
        }
    }

    while let Some(result) = connections.join_next().await {
        if let Err(error) = result {
            tracing::error!(%error, "connection task failed during shutdown");
        }
    }
    if local {
        endpoint.close().await;
    }
    // Host shutdown belongs to the combined supervisor, after both listeners drain.
}

async fn run_connection(
    connection: Connection,
    local: bool,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    mut shutdown: watch::Receiver<bool>,
) {
    let id = connection.remote_id();
    if local && id != context.local_client {
        connection.close(1u32.into(), b"unauthorized");
        return;
    }
    let mut revoked = context.revoked.subscribe();
    let dirs = host.dirs.clone();
    let static_keys = context.config.authorized_keys_file.clone();
    let client = if local {
        Client::Local
    } else {
        let paired = match tokio::task::spawn_blocking(move || {
            crate::auth::is_authorized(&dirs.config, &dirs.data, id, static_keys.as_deref())
        })
        .await
        {
            Ok(paired) => paired,
            Err(error) => {
                tracing::warn!(%error, "authorized key lookup task failed");
                false
            }
        };
        if !paired {
            tracing::info!(%id, "unpaired client connected; pair it or add this id to authorized keys");
        }
        Client::Machine { id, paired }
    };
    let session = Arc::new(Mutex::new(Session::new(client)));
    let mut streams = JoinSet::new();
    // Streams stop only after this connection is closed, so a client observes
    // the close reason (quit or shutdown) before any of its streams end.
    let (stop_streams, streams_shutdown) = watch::channel(false);

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    // Machines and web pages see an ordinary disconnect and retry.
                    if local && context.quitting.load(Ordering::Acquire) {
                        connection.close(QUIT_CLOSE_CODE.into(), b"quit");
                    } else {
                        connection.close(0u32.into(), b"shutdown");
                    }
                    let _ = stop_streams.send(true);
                    break;
                }
            }
            notice = revoked.recv(), if !local => {
                // Fail closed if we missed a revocation during a burst.
                if notice.map_or(true, |removed| removed == id) {
                    connection.close(1u32.into(), b"unauthorized");
                    break;
                }
            }
            stream = connection.accept_bi() => match stream {
                Ok((send, recv)) => {
                    let connection = connection.clone();
                    let host = Arc::clone(&host);
                    let context = Arc::clone(&context);
                    let session = Arc::clone(&session);
                    let stream_shutdown = streams_shutdown.clone();
                    streams.spawn(process_stream(
                        connection,
                        host,
                        context,
                        session,
                        send,
                        recv,
                        stream_shutdown,
                    ));
                }
                Err(_) => break,
            },
            Some(result) = streams.join_next(), if !streams.is_empty() => {
                if let Err(error) = result {
                    tracing::error!(%error, "request stream task failed");
                }
            }
        }
    }

    while let Some(result) = streams.join_next().await {
        if let Err(error) = result {
            tracing::error!(%error, "request stream task failed during connection shutdown");
        }
    }

    if let Err(error) = cleanup_session(&host, &context.folders, &session).await {
        tracing::error!(?error, "connection cleanup failed");
    }
}

async fn process_stream(
    connection: Connection,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    session: Arc<Mutex<Session>>,
    mut send: SendStream,
    mut recv: RecvStream,
    shutdown: watch::Receiver<bool>,
) {
    // A paired client may open an RPC with a file body (writes, formatting
    // text), so the budget is chosen from this connection's auth state before
    // any body is read: a stranger still cannot make the daemon allocate more
    // than the intake cap.
    let limit = if session.lock().await.require_paired().is_ok() {
        MAX_FRAME_BYTES
    } else {
        MAX_REQUEST_FRAME_BYTES
    };
    let Routed {
        host: destination,
        open,
    } = match timeout(
        STREAM_READ_TIMEOUT,
        read_frame_with_limit::<Routed<Open>>(&mut recv, limit),
    )
    .await
    {
        Ok(Ok(open)) => open,
        Ok(Err(error)) => {
            tracing::warn!(%error, "invalid stream open frame");
            return;
        }
        Err(_) => {
            tracing::warn!("stream open frame timed out");
            return;
        }
    };
    // One pairing gate for every stream; an RPC is checked per request by dispatch.
    if !matches!(open, Open::Rpc(_)) {
        let paired = session.lock().await.require_paired();
        if let Err(error) = paired {
            if write_response(&mut send, &Err(error)).await {
                close_unauthorized(&connection, &mut send).await;
            }
            return;
        }
    }
    if destination.is_some() && matches!(open, Open::Events) {
        write_response(&mut send, &Err(route::routed_events_error())).await;
        return;
    }
    let destination = match route::destination(&context, &session, destination.as_deref()).await {
        Ok(destination) => destination,
        Err(error) => {
            write_response(&mut send, &Err(error)).await;
            return;
        }
    };

    let response = match open {
        Open::Rpc(request) => {
            // Bound RPC execution only. Stream intake and response backpressure hold no permit.
            let permits = context.permits_for(&destination);
            let permit = tokio::select! {
                _ = connection.closed() => return,
                permit = permits.acquire() => permit,
            };
            let Ok(_permit) = permit else {
                return;
            };
            if let Destination::Machine(upstream) = destination {
                let response = tokio::select! {
                    _ = connection.closed() => return,
                    response = upstream.call(&request) => response,
                };
                drop(_permit);
                // An authorization failure there does not revoke this local client.
                write_response(&mut send, &response).await;
                return;
            }
            dispatch::handle(&host, &context, &session, request).await
        }
        Open::Events => {
            events::run(
                session,
                context.host_events.clone(),
                connection,
                send,
                shutdown,
            )
            .await;
            return;
        }
        open => {
            serve_open(
                destination,
                open,
                host,
                context,
                &session,
                StreamWriter::quic(send, connection.clone()),
                StreamReader::quic(recv),
                shutdown,
            )
            .await;
            return;
        }
    };
    let unauthorized = matches!(&response, Err(WireError::Unauthorized { .. }));
    if !write_response(&mut send, &response).await {
        return;
    }
    if unauthorized {
        close_unauthorized(&connection, &mut send).await;
    }
}

async fn write_response(send: &mut SendStream, response: &Response) -> bool {
    match timeout(STREAM_WRITE_TIMEOUT, write_frame(send, response)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(%error, "failed to write response frame");
            return false;
        }
        Err(_) => {
            tracing::warn!("response frame timed out");
            return false;
        }
    }
    if let Err(error) = send.finish() {
        tracing::warn!(%error, "failed to finish response stream");
        return false;
    }
    true
}

async fn close_unauthorized(connection: &Connection, send: &mut SendStream) {
    // Let the peer read the stream error before CONNECTION_CLOSE invalidates in-flight data.
    let _ = timeout(UNAUTHORIZED_ACK_TIMEOUT, send.stopped()).await;
    connection.close(1u32.into(), b"unauthorized");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;

    fn service(scratch: &std::path::Path) -> (Arc<Host>, Arc<dispatch::ServerContext>) {
        let host = Arc::new(
            Host::new(
                HostOptions::new(axome_core::HostDirs::under(scratch), "test.db"),
                Arc::new(|_| Ok(())),
            )
            .unwrap(),
        );
        let context = Arc::new(dispatch::ServerContext::for_test(
            &host,
            broadcast::channel(4).0,
        ));
        (host, context)
    }

    fn free_port() -> SocketAddr {
        UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
    }

    #[tokio::test]
    async fn shutdown_during_membership_dial_does_not_rebind() {
        let scratch = tempfile::tempdir().unwrap();
        let (host, context) = service(scratch.path());
        let coordinator = Identity::load_or_generate(scratch.path(), "coordinator")
            .unwrap()
            .id();
        // Nothing answers there, so the worker stays dialing or backing off.
        fs::write(
            context.dirs.data.join("membership.json"),
            serde_json::json!({
                "coordinator_id": coordinator.to_string(),
                "synced_at": "2026-01-01T00:00:00Z",
                "machines": [{
                    "id": coordinator.to_string(),
                    "name": "coordinator",
                    "addresses": [free_port().to_string()],
                }],
                "relays": [],
            })
            .to_string(),
        )
        .unwrap();
        crate::membership::resume(&context, coordinator).await;
        timeout(Duration::from_secs(5), async {
            while context.network.current().await.is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the worker binds an outbound endpoint to dial");

        teardown(host, &context).await;
        assert!(context.network.current().await.is_none());
        assert!(context.network.get(&context).await.is_err());
        assert!(context.network.current().await.is_none());
    }

    #[tokio::test]
    async fn network_on_racing_shutdown_leaves_no_listener() {
        let scratch = tempfile::tempdir().unwrap();
        let (host, context) = service(scratch.path());
        let listen = free_port();

        // Turning network access off live is not shutdown: outbound calls still redial.
        context
            .network
            .listen(&host, &context, listen, true)
            .await
            .unwrap();
        context
            .network
            .listen(&host, &context, listen, false)
            .await
            .unwrap();
        context.network.get(&context).await.unwrap();

        // Either may win the slot; neither order may leave a listener.
        let _ = tokio::join!(
            context.network.listen(&host, &context, listen, true),
            teardown(Arc::clone(&host), &context),
        );
        assert!(context.network.current().await.is_none());
        UdpSocket::bind(listen).expect("listener closed");

        assert!(context
            .network
            .listen(&host, &context, listen, true)
            .await
            .is_err());
        assert!(context.network.current().await.is_none());
        UdpSocket::bind(listen).expect("nothing bound after shutdown");
    }
}
