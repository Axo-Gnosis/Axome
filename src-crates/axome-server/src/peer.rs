//! Serves one iroh endpoint: accepts connections, admits each stream and
//! writes its response.
use crate::{
    context::ServerContext,
    dispatch, events,
    open::serve_open,
    route::{self, Destination},
    session::{cleanup_session, Client, Session},
    stream::{StreamReader, StreamWriter},
};
use axome_client::{
    client::QUIT_CLOSE_CODE,
    transport::{Connection, Endpoint, RecvStream, SendStream},
    wire::{read_frame_with_limit, write_frame},
};
use axome_core::Host;
use axome_protocol::rpc::{
    Open, Response, Routed, WireError, MAX_FRAME_BYTES, MAX_REQUEST_FRAME_BYTES,
};
use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    sync::{watch, Mutex},
    task::JoinSet,
    time::timeout,
};

pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const UNAUTHORIZED_ACK_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) async fn run_server(
    endpoint: Endpoint,
    local: bool,
    host: Arc<Host>,
    context: Arc<ServerContext>,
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
    context: Arc<ServerContext>,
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
        let is_coordinator = context.config.coordinator();
        let client = match tokio::task::spawn_blocking(move || {
            if crate::auth::is_authorized(&dirs.config, &dirs.data, id, static_keys.as_deref()) {
                Client::Machine { id, paired: true }
            } else if is_coordinator && crate::auth::is_share_host(&dirs.data, id) {
                Client::ShareHost { id }
            } else {
                Client::Machine { id, paired: false }
            }
        })
        .await
        {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!(%error, "authorized key lookup task failed");
                Client::Machine { id, paired: false }
            }
        };
        if matches!(client, Client::Machine { paired: false, .. }) {
            tracing::info!(%id, "unpaired client connected; pair it or add this id to authorized keys");
        }
        client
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
    context: Arc<ServerContext>,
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
    // A ShareHost session may open ONLY `Open::Events` (filtered to MachinesChanged).
    if !matches!(open, Open::Rpc(_)) {
        let allowed = {
            let guard = session.lock().await;
            if matches!(open, Open::Events) && guard.is_share_host() {
                Ok(())
            } else {
                guard.require_paired()
            }
        };
        if let Err(error) = allowed {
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
