//! `SHARE_ALPN` dialing, framing, blob upload, verified reads, and wire error helpers.

use crate::endpoint::Network;
use axome_client::{
    transport::{Connection, RecvStream},
    wire::{
        read_frame_with_limit, read_raw_frame_with_limit, write_frame_with_limit,
        write_raw_frame_parts,
    },
    MachineId,
};
use axome_core::services::share::StagedFile;
use axome_protocol::{
    rpc::{WireError, MAX_FRAME_BYTES},
    server_config::SharedRelay,
    share::{
        ArtifactFileEntry, ShareControlReply, ShareControlRequest, ShareHostStatus, SHARE_ALPN,
    },
};
use futures_util::future::try_join_all;
use std::{
    collections::{HashMap, HashSet},
    io,
    time::Duration,
};
use tokio::time::timeout;

pub(super) const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const CONTROL_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const PAIR_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONCURRENT_BLOB_UPLOADS: usize = 6;

pub(super) async fn dial_endpoint(
    network: &Network,
    id: MachineId,
    hints: &[String],
    relays: &[SharedRelay],
    host_id: &str,
) -> Result<Connection, WireError> {
    if !relays.is_empty() {
        network
            .ensure_relays(relays)
            .await
            .map_err(|error| unavailable(host_id, error))?;
    }
    let addr = network.address_of_with_relays(id, hints, relays).await;
    if addr.addrs.is_empty() {
        return Err(unavailable(host_id, "No reachable address or relay"));
    }
    timeout(DIAL_TIMEOUT, network.endpoint().connect(addr, SHARE_ALPN))
        .await
        .map_err(|_| unavailable(host_id, "timed out connecting to share host"))?
        .map_err(|error| unavailable(host_id, error))
}

pub(super) async fn open_and_send(
    conn: &Connection,
    host_id: &str,
    request: &ShareControlRequest,
    limit_timeout: Duration,
) -> Result<(ShareControlReply, RecvStream), WireError> {
    timeout(limit_timeout, async {
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|error| unavailable(host_id, error))?;
        write_frame_with_limit(&mut send, request, MAX_FRAME_BYTES)
            .await
            .map_err(|error| unavailable(host_id, error))?;
        send.finish().map_err(|error| unavailable(host_id, error))?;
        let reply = read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES)
            .await
            .map_err(|error| unavailable(host_id, error))?;
        Ok((reply, recv))
    })
    .await
    .map_err(|_| unavailable(host_id, "share host request timed out"))?
}

pub(super) async fn send_on(
    conn: &Connection,
    host_id: &str,
    request: &ShareControlRequest,
    limit_timeout: Duration,
) -> Result<ShareControlReply, WireError> {
    let (reply, _) = open_and_send(conn, host_id, request, limit_timeout).await?;
    Ok(reply)
}

async fn upload_one_blob(
    conn: &Connection,
    host_id: &str,
    upload_id: &str,
    hash: &str,
    bytes: &[u8],
    blob_limit: usize,
) -> Result<(), WireError> {
    timeout(CONTROL_TIMEOUT, async {
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|error| unavailable(host_id, error))?;
        let meta = ShareControlRequest::UploadBlob {
            upload_id: upload_id.to_owned(),
            blake3: hash.to_owned(),
            size: bytes.len() as u64,
        };
        write_frame_with_limit(&mut send, &meta, MAX_FRAME_BYTES)
            .await
            .map_err(|error| unavailable(host_id, error))?;
        write_raw_frame_parts(&mut send, &[], bytes, blob_limit)
            .await
            .map_err(|error| unavailable(host_id, error))?;
        send.finish().map_err(|error| unavailable(host_id, error))?;
        match read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES)
            .await
            .map_err(|error| unavailable(host_id, error))?
        {
            ShareControlReply::BlobUploaded => Ok(()),
            ShareControlReply::Error(error) => Err(error),
            other => Err(unexpected_reply(host_id, other)),
        }
    })
    .await
    .map_err(|_| unavailable(host_id, "share host blob upload timed out"))?
}

pub(super) async fn upload_missing_blobs(
    conn: &Connection,
    host_id: &str,
    upload_id: &str,
    max_artifact_bytes: u64,
    missing_hashes: &[String],
    files: &[StagedFile],
) -> Result<(), WireError> {
    let blob_limit = usize::try_from(max_artifact_bytes).unwrap_or(usize::MAX);
    let to_upload: Vec<(&str, &[u8])> = {
        let mut by_hash: HashMap<&str, &[u8]> = HashMap::with_capacity(files.len());
        for file in files {
            by_hash
                .entry(file.entry.blake3.as_str())
                .or_insert(file.bytes.as_slice());
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for hash in missing_hashes {
            if !seen.insert(hash.as_str()) {
                continue;
            }
            let Some(bytes) = by_hash.get(hash.as_str()) else {
                return Err(WireError::InvalidArgument {
                    message: format!("Share host requested missing staged blob '{hash}'"),
                });
            };
            if bytes.len() as u64 > max_artifact_bytes {
                return Err(WireError::InvalidArgument {
                    message: format!(
                        "Artifact blob '{hash}' exceeds host limit ({max_artifact_bytes} bytes)"
                    ),
                });
            }
            out.push((hash.as_str(), *bytes));
        }
        out
    };

    for chunk in to_upload.chunks(MAX_CONCURRENT_BLOB_UPLOADS) {
        try_join_all(chunk.iter().map(|(hash, bytes)| {
            upload_one_blob(conn, host_id, upload_id, hash, bytes, blob_limit)
        }))
        .await?;
    }
    Ok(())
}

pub(super) async fn read_raw_entry(
    recv: &mut RecvStream,
    host_id: &str,
    entry: &ArtifactFileEntry,
) -> Result<Vec<u8>, WireError> {
    let limit = usize::try_from(entry.size).map_err(|_| {
        unavailable(
            host_id,
            format!(
                "artifact file '{}' size overflow: {}",
                entry.path, entry.size
            ),
        )
    })?;
    let bytes = timeout(CONTROL_TIMEOUT, read_raw_frame_with_limit(recv, limit))
        .await
        .map_err(|_| unavailable(host_id, "timed out reading artifact payload"))?
        .map_err(|error| unavailable(host_id, error))?;
    if bytes.len() as u64 != entry.size {
        return Err(unavailable(
            host_id,
            format!(
                "artifact file '{}' size mismatch: expected {}, got {}",
                entry.path,
                entry.size,
                bytes.len()
            ),
        ));
    }
    let actual_hash = blake3::hash(&bytes);
    if actual_hash.to_hex().as_str() != entry.blake3 {
        return Err(unavailable(
            host_id,
            format!(
                "artifact file '{}' blake3 mismatch: expected {}, got {}",
                entry.path,
                entry.blake3,
                actual_hash.to_hex()
            ),
        ));
    }
    Ok(bytes.to_vec())
}

pub(super) fn offline_status(id: String, error: String) -> ShareHostStatus {
    ShareHostStatus {
        id,
        connected: false,
        route: None,
        error: Some(error),
        active_artifacts: 0,
        used_bytes: 0,
        limits: None,
    }
}

pub(super) fn unavailable(host_id: &str, message: impl ToString) -> WireError {
    WireError::ShareHostUnavailable {
        host: host_id.to_owned(),
        message: message.to_string(),
    }
}

pub(super) fn unexpected_reply(host_id: &str, reply: ShareControlReply) -> WireError {
    unavailable(
        host_id,
        format!("unexpected reply from share host: {reply:?}"),
    )
}

pub(super) fn io_wire(error: io::Error) -> WireError {
    WireError::Io {
        message: error.to_string(),
    }
}

pub(super) fn wire_message(error: &WireError) -> String {
    match error {
        WireError::ShareHostUnavailable { message, .. }
        | WireError::HostUnavailable { message, .. }
        | WireError::Unauthorized { message }
        | WireError::InvalidArgument { message }
        | WireError::NotFound { message }
        | WireError::Io { message }
        | WireError::Database { message }
        | WireError::Internal { message }
        | WireError::ShareSlugTaken { message, .. } => message.clone(),
        other => format!("{other:?}"),
    }
}
