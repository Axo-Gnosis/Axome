//! Iroh QUIC control plane on `SHARE_ALPN` (`b"axome-share/1"`).

use crate::{
    auth,
    config::validate_coordinator_spec,
    mirror::MirrorHandle,
    store::{PublishBeginInput, ShareStore, UpdateMetadataInput},
};
use axome_client::{
    relay::{build_iroh_relay_config, ca_tls_config, Pins},
    transport::{builder_with_alpn, connection_route, Connection, Endpoint},
    wire::{
        read_frame_with_limit, read_raw_frame_with_limit, write_frame_with_limit,
        write_raw_frame_parts,
    },
    Identity, MachineId,
};
use axome_protocol::{
    rpc::{WireError, MAX_FRAME_BYTES, MAX_REQUEST_FRAME_BYTES},
    server_config::SharedRelay,
    share::{ArtifactDetail, ShareControlReply, ShareControlRequest, ShareHostStatus, SHARE_ALPN},
};
use iroh::{endpoint::PortmapperConfig, RelayMap, RelayMode};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::{watch, Mutex, Notify};

/// Shared state for the iroh control accept loop.
pub struct ControlContext {
    pub machine_id: MachineId,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub authorized_keys_file: Option<PathBuf>,
    pub store: Arc<ShareStore>,
    pub mirror: MirrorHandle,
    pub gc_notify: Arc<Notify>,
    pairing_lock: Mutex<()>,
}

impl ControlContext {
    pub fn new(
        machine_id: MachineId,
        config_dir: PathBuf,
        data_dir: PathBuf,
        authorized_keys_file: Option<PathBuf>,
        store: Arc<ShareStore>,
        mirror: MirrorHandle,
        gc_notify: Arc<Notify>,
    ) -> Self {
        Self {
            machine_id,
            config_dir,
            data_dir,
            authorized_keys_file,
            store,
            mirror,
            gc_notify,
            pairing_lock: Mutex::new(()),
        }
    }
}

/// Bind the `axome-share` iroh endpoint with `SHARE_ALPN` and optional relays.
pub async fn bind_endpoint(
    identity: &Identity,
    listen: SocketAddr,
    port_mapping: bool,
    relays: &[SharedRelay],
) -> anyhow::Result<(Endpoint, Pins)> {
    let pins = Pins::default();
    let tls = ca_tls_config(pins.clone());
    let mut builder = builder_with_alpn(identity, SHARE_ALPN, true)
        .relay_mode(RelayMode::Custom(RelayMap::empty()))
        .portmapper_config(if port_mapping {
            PortmapperConfig::default()
        } else {
            PortmapperConfig::Disabled
        })
        .ca_tls_config(tls);
    if !listen.ip().is_unspecified() {
        builder = builder.clear_ip_transports();
    }
    builder = builder
        .bind_addr(listen)
        .map_err(|error| anyhow::anyhow!("configure iroh listen address {listen}: {error}"))?;
    let endpoint = builder
        .bind()
        .await
        .map_err(|error| anyhow::anyhow!("bind iroh endpoint on {listen}: {error:#}"))?;

    let mut initial_pins: HashMap<String, HashSet<[u8; 32]>> = HashMap::new();
    for relay in relays {
        let (parsed, cfg) = build_iroh_relay_config(relay)?;
        parsed.record_pin(&mut initial_pins);
        endpoint.insert_relay(parsed.url, Arc::new(cfg)).await;
    }
    if !initial_pins.is_empty() {
        *pins.write() = initial_pins;
    }
    Ok((endpoint, pins))
}

fn max_raw_frame_bytes(max_artifact_bytes: u64) -> usize {
    usize::try_from(max_artifact_bytes)
        .unwrap_or(usize::MAX)
        .min(u32::MAX as usize)
}

/// Run the incoming connection accept loop until shutdown.
pub async fn serve(
    endpoint: Endpoint,
    context: Arc<ControlContext>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        let incoming = tokio::select! {
            _ = shutdown.changed() => break,
            incoming = endpoint.accept() => match incoming {
                Some(incoming) => incoming,
                None => break,
            },
        };
        let context = Arc::clone(&context);
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            match incoming.await {
                Ok(connection) => handle_connection(connection, context, shutdown).await,
                Err(error) => tracing::debug!(%error, "incoming share connection failed"),
            }
        });
    }
}

async fn handle_connection(
    connection: Connection,
    context: Arc<ControlContext>,
    mut shutdown: watch::Receiver<bool>,
) {
    let remote_id = connection.remote_id();

    loop {
        let (mut send, mut recv) = tokio::select! {
            _ = shutdown.changed() => break,
            stream = connection.accept_bi() => match stream {
                Ok(stream) => stream,
                Err(_) => break,
            },
        };

        let config_dir = context.config_dir.clone();
        let data_dir = context.data_dir.clone();
        let extra_keys = context.authorized_keys_file.clone();
        let authorized = tokio::task::spawn_blocking(move || {
            auth::is_authorized_publisher(&config_dir, &data_dir, remote_id, extra_keys.as_deref())
        })
        .await
        .unwrap_or(false);

        let read_limit = if authorized {
            MAX_FRAME_BYTES
        } else {
            MAX_REQUEST_FRAME_BYTES
        };

        let request = match read_frame_with_limit::<ShareControlRequest>(&mut recv, read_limit)
            .await
        {
            Ok(request) => request,
            Err(error) => {
                tracing::debug!(peer = %remote_id, %error, "rejected share control frame");
                let reply = ShareControlReply::Error(WireError::InvalidArgument {
                    message: error.to_string(),
                });
                let _ = write_frame_with_limit(&mut send, &reply, MAX_REQUEST_FRAME_BYTES).await;
                let _ = send.finish();
                continue;
            }
        };

        if !authorized {
            let reply = match request {
                ShareControlRequest::Pair {
                    token,
                    name,
                    coordinator,
                } => handle_pair(&context, remote_id, token, name, coordinator).await,
                _ => ShareControlReply::Error(WireError::Unauthorized {
                    message: "peer is not authorized to control this share host".into(),
                }),
            };
            if let Err(error) =
                write_frame_with_limit(&mut send, &reply, MAX_REQUEST_FRAME_BYTES).await
            {
                tracing::debug!(peer = %remote_id, %error, "failed to send share control reply");
            }
            let _ = send.finish();
            continue;
        }

        if let Err(error) =
            handle_authorized(&context, &connection, request, &mut send, &mut recv).await
        {
            tracing::debug!(peer = %remote_id, %error, "share control stream failed");
        }
        let _ = send.finish();
    }
}

async fn handle_pair(
    context: &Arc<ControlContext>,
    remote_id: MachineId,
    token: String,
    name: String,
    coordinator: Option<axome_protocol::share::CoordinatorMirrorSpec>,
) -> ShareControlReply {
    if let Some(ref spec) = coordinator {
        if let Err(error) = validate_coordinator_spec(spec) {
            return ShareControlReply::Error(WireError::InvalidArgument {
                message: format!("{error:#}"),
            });
        }
    }

    let _guard = context.pairing_lock.lock().await;
    let config_dir = context.config_dir.clone();
    let data_dir = context.data_dir.clone();
    let spec_to_save = coordinator.clone();

    let result = tokio::task::spawn_blocking(move || -> Result<bool, WireError> {
        // Pre-check directory writability before burning the single-use token.
        auth::check_dir_writable(&config_dir).map_err(|error| WireError::Io {
            message: format!("config directory is not writable: {error}"),
        })?;
        if spec_to_save.is_some() {
            auth::check_dir_writable(&data_dir).map_err(|error| WireError::Io {
                message: format!("data directory is not writable: {error}"),
            })?;
        }

        let valid =
            auth::consume_pairing_token(&config_dir, &token).map_err(|error| WireError::Io {
                message: format!("consume pairing token: {error}"),
            })?;
        if !valid {
            return Ok(false);
        }

        let appended =
            auth::append_authorized_if_absent(&config_dir, remote_id, &name).map_err(|error| {
                WireError::Io {
                    message: format!("persist authorized publisher: {error}"),
                }
            })?;
        if let Some(ref spec) = spec_to_save {
            if let Err(error) = auth::write_coordinator_spec(&data_dir, spec) {
                if appended {
                    if let Err(rollback_err) = auth::remove_authorized(&config_dir, remote_id) {
                        tracing::warn!(
                            peer = %remote_id,
                            %rollback_err,
                            "failed to roll back authorized_keys after coordinator write failure"
                        );
                    }
                }
                return Err(WireError::Io {
                    message: format!("persist coordinator mirror spec: {error}"),
                });
            }
        }
        Ok(true)
    })
    .await;

    match result {
        Ok(Ok(true)) => {
            if let Some(spec) = coordinator {
                context.mirror.set(Some(spec));
            }
            ShareControlReply::Paired
        }
        Ok(Ok(false)) => ShareControlReply::Error(WireError::Unauthorized {
            message: "invalid or expired pairing token".into(),
        }),
        Ok(Err(error)) => ShareControlReply::Error(error),
        Err(error) => ShareControlReply::Error(WireError::Internal {
            message: format!("pairing task failed: {error}"),
        }),
    }
}

async fn handle_authorized(
    context: &Arc<ControlContext>,
    connection: &Connection,
    request: ShareControlRequest,
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
) -> Result<(), axome_client::ClientError> {
    let host_id = context.machine_id.to_string();
    let store = Arc::clone(&context.store);
    let max_artifact_bytes = store.limits().max_artifact_bytes;
    let raw_limit = max_raw_frame_bytes(max_artifact_bytes);
    let route = connection_route(connection);

    let reply = match request {
        ShareControlRequest::Pair {
            token,
            name,
            coordinator,
        } => handle_pair(context, connection.remote_id(), token, name, coordinator).await,
        ShareControlRequest::Status => {
            run_reply(move || {
                let (active_artifacts, used_bytes) = store.usage()?;
                Ok(ShareControlReply::Status(ShareHostStatus {
                    id: host_id,
                    connected: true,
                    route,
                    error: None,
                    active_artifacts,
                    used_bytes,
                    limits: Some(store.limits().to_wire()),
                }))
            })
            .await
        }
        ShareControlRequest::List => {
            run_reply(move || {
                let mut list = store.list()?;
                for item in &mut list {
                    item.host_id = host_id.clone();
                }
                Ok(ShareControlReply::List(list))
            })
            .await
        }
        ShareControlRequest::Inspect { id } => {
            run_reply(move || {
                Ok(ShareControlReply::Artifact(stamp(
                    store.inspect(&id)?,
                    &host_id,
                )))
            })
            .await
        }
        ShareControlRequest::ReadFile { id, path } => {
            let lookup = run_store(move || store.inspect_for_read_file(&id, &path)).await;
            match lookup {
                Ok((file, blob_path)) => {
                    if file.size > max_artifact_bytes {
                        let reply = ShareControlReply::Error(WireError::TooLarge {
                            size: file.size,
                            limit: max_artifact_bytes,
                        });
                        return write_frame_with_limit(send, &reply, MAX_FRAME_BYTES).await;
                    }
                    let bytes = match tokio::fs::read(&blob_path).await {
                        Ok(bytes) if bytes.len() as u64 == file.size => bytes,
                        Ok(bytes) => {
                            let reply = ShareControlReply::Error(WireError::Io {
                                message: format!(
                                    "blob size mismatch for '{}': expected {}, got {}",
                                    file.path,
                                    file.size,
                                    bytes.len()
                                ),
                            });
                            return write_frame_with_limit(send, &reply, MAX_FRAME_BYTES).await;
                        }
                        Err(error) => {
                            let reply = ShareControlReply::Error(WireError::Io {
                                message: format!("read blob for '{}': {error}", file.path),
                            });
                            return write_frame_with_limit(send, &reply, MAX_FRAME_BYTES).await;
                        }
                    };
                    let manifest = ShareControlReply::File { file };
                    write_frame_with_limit(send, &manifest, MAX_FRAME_BYTES).await?;
                    write_raw_frame_parts(send, &[], &bytes, raw_limit).await?;
                    return Ok(());
                }
                Err(error) => ShareControlReply::Error(error),
            }
        }
        ShareControlRequest::PullBundle { id } => {
            let lookup = run_store(move || {
                let entries = store.inspect_for_bundle(&id)?;
                for (entry, blob_path) in &entries {
                    if entry.size > max_artifact_bytes {
                        return Err(WireError::TooLarge {
                            size: entry.size,
                            limit: max_artifact_bytes,
                        });
                    }
                    let meta = std::fs::metadata(blob_path).map_err(|error| WireError::Io {
                        message: format!("stat blob for '{}': {error}", entry.path),
                    })?;
                    if meta.len() != entry.size {
                        return Err(WireError::Io {
                            message: format!(
                                "blob size mismatch for '{}': expected {}, got {}",
                                entry.path,
                                entry.size,
                                meta.len()
                            ),
                        });
                    }
                }
                Ok(entries)
            })
            .await;

            match lookup {
                Ok(entries) => {
                    let manifest = ShareControlReply::Bundle {
                        files: entries.iter().map(|(e, _)| e.clone()).collect(),
                    };
                    write_frame_with_limit(send, &manifest, MAX_FRAME_BYTES).await?;
                    for (entry, blob_path) in entries {
                        let bytes = tokio::fs::read(&blob_path).await.map_err(|error| {
                            axome_client::ClientError::Transport(format!(
                                "read blob for '{}': {error}",
                                entry.path
                            ))
                        })?;
                        if bytes.len() as u64 != entry.size {
                            return Err(axome_client::ClientError::Transport(format!(
                                "blob size mismatch while streaming '{}'",
                                entry.path
                            )));
                        }
                        write_raw_frame_parts(send, &[], &bytes, raw_limit).await?;
                    }
                    return Ok(());
                }
                Err(error) => ShareControlReply::Error(error),
            }
        }
        ShareControlRequest::PublishBegin {
            existing_id,
            custom_slug,
            title,
            note,
            csp,
            spa_fallback,
            expiry,
            password,
            project,
            publisher_machine,
            source_session_id,
            files,
        } => {
            run_reply(move || {
                let plan = store.publish_begin(PublishBeginInput {
                    existing_id,
                    custom_slug,
                    title,
                    note,
                    csp,
                    spa_fallback,
                    expiry,
                    password,
                    project,
                    publisher_machine,
                    source_session_id,
                    files,
                })?;
                Ok(ShareControlReply::PublishPlan(plan))
            })
            .await
        }
        ShareControlRequest::UploadBlob {
            upload_id,
            blake3,
            size,
        } => {
            if size > max_artifact_bytes {
                ShareControlReply::Error(WireError::TooLarge {
                    size,
                    limit: max_artifact_bytes,
                })
            } else {
                match read_raw_frame_with_limit(recv, raw_limit).await {
                    Ok(bytes) if bytes.len() as u64 != size => {
                        ShareControlReply::Error(WireError::InvalidArgument {
                            message: format!(
                                "blob '{blake3}' frame size mismatch: declared {size}, got {}",
                                bytes.len()
                            ),
                        })
                    }
                    Ok(bytes) => {
                        run_reply(move || {
                            store.upload_blob(&upload_id, &blake3, &bytes)?;
                            Ok(ShareControlReply::BlobUploaded)
                        })
                        .await
                    }
                    Err(error) => ShareControlReply::Error(WireError::InvalidArgument {
                        message: error.to_string(),
                    }),
                }
            }
        }
        ShareControlRequest::PublishCommit { upload_id } => {
            run_reply(move || {
                Ok(ShareControlReply::Artifact(stamp(
                    store.publish_commit(&upload_id)?,
                    &host_id,
                )))
            })
            .await
        }
        ShareControlRequest::UpdateMetadata {
            id,
            title,
            new_slug,
            expiry,
            lock_csp_self_contained,
        } => {
            run_reply(move || {
                Ok(ShareControlReply::Artifact(stamp(
                    store.update_metadata(UpdateMetadataInput {
                        id,
                        title,
                        new_slug,
                        expiry,
                        lock_csp_self_contained,
                    })?,
                    &host_id,
                )))
            })
            .await
        }
        ShareControlRequest::SetPassword { id, password } => {
            run_reply(move || {
                Ok(ShareControlReply::Artifact(stamp(
                    store.set_password(&id, password.as_deref())?,
                    &host_id,
                )))
            })
            .await
        }
        ShareControlRequest::SetActiveVersion { id, version } => {
            run_reply(move || {
                Ok(ShareControlReply::Artifact(stamp(
                    store.set_active_version(&id, version)?,
                    &host_id,
                )))
            })
            .await
        }
        ShareControlRequest::DropVersion { id, version } => {
            run_reply(move || {
                Ok(ShareControlReply::Artifact(stamp(
                    store.drop_version(&id, version)?,
                    &host_id,
                )))
            })
            .await
        }
        ShareControlRequest::Revoke { id } => {
            let gc_notify = Arc::clone(&context.gc_notify);
            run_reply(move || {
                store.revoke(&id)?;
                gc_notify.notify_one();
                Ok(ShareControlReply::Revoked)
            })
            .await
        }
        ShareControlRequest::RevokeAll => {
            let gc_notify = Arc::clone(&context.gc_notify);
            run_reply(move || {
                let count = store.revoke_all()?;
                gc_notify.notify_one();
                Ok(ShareControlReply::RevokedAll(count))
            })
            .await
        }
    };

    write_frame_with_limit(send, &reply, MAX_FRAME_BYTES).await
}

async fn run_reply(
    op: impl FnOnce() -> Result<ShareControlReply, WireError> + Send + 'static,
) -> ShareControlReply {
    match run_store(op).await {
        Ok(reply) => reply,
        Err(error) => ShareControlReply::Error(error),
    }
}

async fn run_store<T: Send + 'static>(
    op: impl FnOnce() -> Result<T, WireError> + Send + 'static,
) -> Result<T, WireError> {
    tokio::task::spawn_blocking(op)
        .await
        .map_err(|error| WireError::Internal {
            message: format!("store task failed: {error}"),
        })?
}

fn stamp(mut detail: ArtifactDetail, host_id: &str) -> ArtifactDetail {
    detail.summary.host_id = host_id.to_owned();
    detail
}
