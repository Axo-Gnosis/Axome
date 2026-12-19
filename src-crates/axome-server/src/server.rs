use crate::{
    config, dispatch, events,
    instance::{private_dir, Instance},
    open::{serve_open, OpenOutcome},
    relay::{self, Destination},
    session::{cleanup_session, Session},
    stream::{StreamReader, StreamWriter},
    web::{self, WebHeartbeat},
};
use anyhow::Context;
use axome_client::{
    tls::{peer_fingerprint, server_config},
    wire::{read_frame_with_limit, write_frame},
    Fingerprint, Identity,
};
use axome_core::{services::completed_runs::CompletedRunStore, Host, HostDirs, HostOptions};
use axome_protocol::local::LOCAL_CLIENT_STEM;
use axome_protocol::rpc::{
    EventFrame, Open, Response, Routed, WireError, MAX_FRAME_BYTES, MAX_REQUEST_FRAME_BYTES,
};
use std::{
    fs, io, net::SocketAddr, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration,
};
use tokio::{
    sync::{broadcast, watch, Mutex, Semaphore},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const UNAUTHORIZED_ACK_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CONNECTIONS: usize = 128;
const MAX_ACTIVE_REQUESTS: usize = 64;
const HOST_EVENT_CAPACITY: usize = 1024;
/// Transcripts of finished runs are bounded by both age and count: a daemon
/// that ran hundreds of tasks today must not fill its disk either way.
const COMPLETED_RUNS_KEPT: usize = 200;
const COMPLETED_RUN_DAYS: i64 = 7;

pub struct ServeOptions {
    pub dirs: HostDirs,
    /// Defaults to `<dirs.config>/server.jsonc`.
    pub config_file: Option<PathBuf>,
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
    pub fingerprint: Fingerprint,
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
    anyhow::ensure!(
        !loaded.coordinator || !listen.ip().to_canonical().is_loopback(),
        "a coordinator cannot listen on loopback"
    );
    let instance = Arc::new(Instance::acquire(&options.dirs)?);
    private_dir(&options.dirs.config)?;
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
    let identity = config::identity(&options.dirs.config, &loaded)?;
    let fingerprint = identity.fingerprint();
    let (host_events, _) = broadcast::channel(HOST_EVENT_CAPACITY);
    let event_sender = host_events.clone();
    let mut host_options = HostOptions::new(options.dirs, DB_FILE);
    host_options.bun = options.bun;
    host_options.supervision = loaded.supervision;
    let host = Arc::new(Host::new(
        host_options,
        Arc::new(move |event| {
            if let Some(event) = events::to_wire(event) {
                let _ = event_sender.send(Arc::new(EventFrame::Host { host: None, event }));
            }
            Ok(())
        }),
    )?);
    let completed = Arc::new(CompletedRunStore::new(
        Arc::clone(&host.db),
        COMPLETED_RUNS_KEPT,
        chrono::Duration::days(COMPLETED_RUN_DAYS),
    ));
    host.configure_completed_runs(Arc::clone(&completed));

    let mut quic_config = server_config(&identity)?;
    quic_config
        .max_incoming(MAX_CONNECTIONS)
        .incoming_buffer_size(1024 * 1024)
        .incoming_buffer_size_total(16 * 1024 * 1024);

    let endpoint = quinn::Endpoint::server(quic_config, listen)
        .with_context(|| format!("bind QUIC server to {listen}"))?;
    let local_addr = endpoint.local_addr()?;
    let local_client =
        Identity::load_or_generate(&host.dirs.data, LOCAL_CLIENT_STEM)?.fingerprint();
    let context = Arc::new(dispatch::ServerContext::new(
        loaded.authorized_keys_file,
        local_client,
        identity,
        host.dirs.clone(),
        config::RunningConfig {
            machine_id: fingerprint.id(),
            path: config_path,
            bound: local_addr,
            coordinator: loaded.coordinator,
            advertise_address: loaded.advertise_address,
            listen: options.listen,
        },
        host_events,
    ));
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let request_permits = Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS));
    let web_addr = web
        .as_ref()
        .map(|(listener, ..)| listener.local_addr())
        .transpose()?;
    let (shutdown, shutdown_rx) = watch::channel(false);
    instance.publish(local_addr, fingerprint)?;
    crate::membership::resume(&context).await?;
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
        permits,
        request_permits,
        shutdown.clone(),
        shutdown_rx,
        tray,
    ));

    Ok(ServerHandle {
        local_addr,
        web_addr,
        fingerprint,
        quit,
        shutdown,
        task,
        _instance: instance,
    })
}

async fn supervise(
    // A dropped handle still has to drain the host before another service can start.
    _instance: Arc<Instance>,
    endpoint: quinn::Endpoint,
    web_listener: Option<(
        tokio::net::TcpListener,
        PathBuf,
        Vec<web::Origin>,
        WebHeartbeat,
    )>,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    permits: Arc<Semaphore>,
    request_permits: Arc<Semaphore>,
    stop: watch::Sender<bool>,
    shutdown: watch::Receiver<bool>,
    tray: Option<JoinHandle<()>>,
) {
    let mut quic = tokio::spawn(run_server(
        endpoint,
        Arc::clone(&host),
        Arc::clone(&context),
        Arc::clone(&permits),
        Arc::clone(&request_permits),
        stop.clone(),
        shutdown.clone(),
    ));
    if let Some((listener, assets, allowed_origins, heartbeat)) = web_listener {
        let mut web = tokio::spawn(web::run(
            listener,
            assets,
            web::WebState::new(
                Arc::clone(&host),
                Arc::clone(&context),
                permits,
                request_permits,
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
    crate::membership::stop(&context).await;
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

async fn run_server(
    endpoint: quinn::Endpoint,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    permits: Arc<Semaphore>,
    request_permits: Arc<Semaphore>,
    stop: watch::Sender<bool>,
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
                    let _ = stop.send(true);
                    break;
                };
                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                    incoming.refuse();
                    continue;
                };
                let host = Arc::clone(&host);
                let context = Arc::clone(&context);
                let mut shutdown = shutdown.clone();
                let request_permits = Arc::clone(&request_permits);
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
                        Ok(Ok(connection)) => run_connection(connection, host, context, request_permits, shutdown).await,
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

    endpoint.close(0u32.into(), b"shutdown");
    while let Some(result) = connections.join_next().await {
        if let Err(error) = result {
            tracing::error!(%error, "connection task failed during shutdown");
        }
    }
    endpoint.wait_idle().await;
    // Host shutdown belongs to the combined supervisor, after both listeners drain.
}

async fn run_connection(
    connection: quinn::Connection,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    request_permits: Arc<Semaphore>,
    mut shutdown: watch::Receiver<bool>,
) {
    let Some(fingerprint) = peer_fingerprint(&connection) else {
        connection.close(1u32.into(), b"no client certificate");
        return;
    };
    let mut revoked = context.revoked.subscribe();
    let dirs = host.dirs.clone();
    let static_keys = context.authorized_keys_file.clone();
    let local =
        fingerprint == context.local_client && connection.remote_address().ip().is_loopback();
    let authorized = local
        || match tokio::task::spawn_blocking(move || {
            crate::auth::is_authorized(
                &dirs.config,
                &dirs.data,
                fingerprint,
                static_keys.as_deref(),
            )
        })
        .await
        {
            Ok(authorized) => authorized,
            Err(error) => {
                tracing::warn!(%error, "authorized key lookup task failed");
                false
            }
        };
    if !authorized {
        tracing::info!(%fingerprint, "unpaired client connected; pair it or add this fingerprint to authorized keys");
    }
    let mut session = Session::new(Some(fingerprint), authorized, local);
    session.peer = Some(connection.remote_address().ip().to_canonical());
    session.local_ip = connection.local_ip().map(|ip| ip.to_canonical());
    let session = Arc::new(Mutex::new(session));
    let mut streams = JoinSet::new();

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    connection.close(0u32.into(), b"shutdown");
                    break;
                }
            }
            notice = revoked.recv(), if !local => {
                // Fail closed if we missed a revocation during a burst.
                if notice.map_or(true, |removed| removed == fingerprint) {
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
                    let request_permits = Arc::clone(&request_permits);
                    let stream_shutdown = shutdown.clone();
                    streams.spawn(process_stream(
                        connection,
                        host,
                        context,
                        session,
                        request_permits,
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
    connection: quinn::Connection,
    host: Arc<Host>,
    context: Arc<dispatch::ServerContext>,
    session: Arc<Mutex<Session>>,
    request_permits: Arc<Semaphore>,
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    shutdown: watch::Receiver<bool>,
) {
    // A paired client may open an RPC with a file body (writes, formatting
    // text), so the budget is chosen from this connection's auth state before
    // any body is read: a stranger still cannot make the daemon allocate more
    // than the intake cap.
    let limit = if session.lock().await.authorized {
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
    if destination.is_some() && matches!(open, Open::Events) {
        write_response(&mut send, &Err(relay::routed_events_error())).await;
        return;
    }
    let destination = match relay::destination(&context, &session, destination.as_deref()).await {
        Ok(destination) => destination,
        Err(error) => {
            write_response(&mut send, &Err(error)).await;
            return;
        }
    };
    if matches!(open, Open::Pty { .. } | Open::Lsp { .. } | Open::Events) {
        let paired = session.lock().await.require_paired();
        if let Err(error) = paired {
            if write_response(&mut send, &Err(error)).await {
                close_unauthorized(&connection, &mut send).await;
            }
            return;
        }
    }

    let response = match open {
        Open::Rpc(request) => {
            // Bound RPC execution only. Stream intake and response backpressure hold no permit.
            let Ok(_permit) = request_permits.acquire_owned().await else {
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
            let outcome = serve_open(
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
            if let OpenOutcome::Unauthorized = outcome {
                connection.close(1u32.into(), b"unauthorized");
            }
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

async fn write_response(send: &mut quinn::SendStream, response: &Response) -> bool {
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

async fn close_unauthorized(connection: &quinn::Connection, send: &mut quinn::SendStream) {
    // Let the peer read the stream error before CONNECTION_CLOSE invalidates in-flight data.
    let _ = timeout(UNAUTHORIZED_ACK_TIMEOUT, send.stopped()).await;
    connection.close(1u32.into(), b"unauthorized");
}
