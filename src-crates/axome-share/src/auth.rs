//! Publisher authorization, pairing tokens, and mirrored coordinator state.

use axome_client::{peer_auth, MachineId};
use axome_protocol::{
    pairing::{PairKind, PairLink},
    server_config::SharedRelay,
    share::CoordinatorMirrorSpec,
};
use serde::Deserialize;
use std::{fs, io, path::Path};

use axome_client::peer_auth::{file_contains_id, sync_dir, AUTHORIZED_KEYS};

const PUBLISHERS_FILE: &str = "publishers.json";
const COORDINATOR_FILE: &str = "coordinator.json";

/// Check whether `id` may control this share host:
/// 1. `<config_dir>/authorized_keys`
/// 2. configured `authorizedKeysFile` (if any)
/// 3. `<data_dir>/publishers.json` (mirrored from coordinator)
pub fn is_authorized_publisher(
    config_dir: &Path,
    data_dir: &Path,
    id: MachineId,
    extra: Option<&Path>,
) -> bool {
    if file_contains_id(&config_dir.join(AUTHORIZED_KEYS), id) {
        return true;
    }
    if extra.is_some_and(|path| file_contains_id(path, id)) {
        return true;
    }
    let id_str = id.to_string();
    match read_publishers(data_dir) {
        Ok(publishers) => publishers.iter().any(|entry| entry == &id_str),
        Err(error) => {
            tracing::warn!(%error, "failed to read mirrored publishers list");
            false
        }
    }
}

/// Append `id` to `<config_dir>/authorized_keys` if absent, returning `true`
/// when a new line was added (used so pairing can roll back on follow-up failure).
pub fn append_authorized_if_absent(
    config_dir: &Path,
    id: MachineId,
    name: &str,
) -> io::Result<bool> {
    peer_auth::append_authorized(config_dir, id, name)
}

/// Remove all entries matching `id` from `<config_dir>/authorized_keys`.
pub fn remove_authorized(config_dir: &Path, id: MachineId) -> io::Result<()> {
    peer_auth::remove_authorized(config_dir, id).map(|_| ())
}

/// Ensure `dir` exists and accepts creating/removing private files.
pub fn check_dir_writable(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let probe = tempfile::NamedTempFile::new_in(dir)?;
    drop(probe);
    Ok(())
}

/// Write a fresh single-use 10-minute pairing token (`0o600`), replacing any previous one.
pub fn write_pairing_token(config_dir: &Path) -> io::Result<String> {
    peer_auth::write_pairing_token(config_dir, false)
}

/// Validate and atomically consume the pending single-use pairing token.
pub fn consume_pairing_token(config_dir: &Path, presented: &str) -> io::Result<bool> {
    peer_auth::consume_pairing_token(config_dir, presented, false).map(|token| token.is_some())
}

pub fn format_pair_link(
    id: MachineId,
    token: &str,
    base_domain: &str,
    addresses: Vec<String>,
    relays: Vec<SharedRelay>,
) -> String {
    PairLink {
        id: id.to_string(),
        token: token.to_owned(),
        kind: PairKind::Share {
            base_domain: base_domain.to_owned(),
            relays,
        },
        addresses,
    }
    .to_string()
}

pub fn read_publishers(data_dir: &Path) -> io::Result<Vec<String>> {
    read_json_optional(data_dir, PUBLISHERS_FILE).map(Option::unwrap_or_default)
}

pub fn write_publishers(data_dir: &Path, publishers: &[String]) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let contents = serde_json::to_vec(publishers).map_err(io::Error::other)?;
    peer_auth::atomic_write_private(data_dir, PUBLISHERS_FILE, &contents, true)
}

pub fn clear_publishers(data_dir: &Path) -> io::Result<()> {
    let path = data_dir.join(PUBLISHERS_FILE);
    match fs::remove_file(path) {
        Ok(()) => sync_dir(data_dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn read_coordinator_spec(data_dir: &Path) -> io::Result<Option<CoordinatorMirrorSpec>> {
    read_json_optional(data_dir, COORDINATOR_FILE)
}

pub fn write_coordinator_spec(data_dir: &Path, spec: &CoordinatorMirrorSpec) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let contents = serde_json::to_vec_pretty(spec).map_err(io::Error::other)?;
    peer_auth::atomic_write_private(data_dir, COORDINATOR_FILE, &contents, true)
}

fn read_json_optional<T: for<'de> Deserialize<'de>>(
    dir: &Path,
    file: &str,
) -> io::Result<Option<T>> {
    match fs::read(dir.join(file)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
