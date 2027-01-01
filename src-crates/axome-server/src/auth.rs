use crate::{context::ServerContext, coordinator};
use axome_client::{
    peer_auth::{self, AUTHORIZED_KEYS},
    MachineId,
};
use axome_protocol::machines::PairedDevice;
use std::{io, path::Path};
/// `extra` is an operator-managed key file (e.g. from the NixOS module) that is
/// read-only to the server; pairing only edits the config-dir file.
///
/// Persisted roster entries marked `declared` carry runtime metadata only and
/// never authorize on their own; declared authority comes from `RunningConfig`.
pub fn is_authorized(
    config_dir: &Path,
    data_dir: &Path,
    id: MachineId,
    extra: Option<&Path>,
) -> bool {
    // Read the roster first: a voluntary leave installs the direct grant
    // before dropping the roster grant, so there is never an admission gap.
    let key = id.to_string();
    let member = match coordinator::list(data_dir) {
        Ok(members) => members.iter().any(|m| !m.declared && m.id == key),
        Err(error) => {
            tracing::warn!(%error, "cannot read coordinator roster");
            false
        }
    };
    member
        || directly_authorized(config_dir, id, extra)
        || crate::membership::authorized(data_dir, &key)
}

pub(crate) fn is_authorized_peer(context: &ServerContext, id: MachineId) -> bool {
    let key = id.to_string();
    context.config.is_declared_member(&key)
        || context.config.is_followed(&key)
        || is_authorized(
            &context.dirs.config,
            &context.dirs.data,
            id,
            context.config.authorized_keys_file.as_deref(),
        )
}

/// True iff `id` is registered as a fleet-shared `axome-share` host on the
/// coordinator (`coordinator_share_hosts.json` or declarative `shareHosts`).
/// Strictly separate from [`is_authorized_peer`]: share hosts never gain normal
/// member/peer authority.
pub(crate) fn is_share_host(context: &ServerContext, id: MachineId) -> bool {
    let key = id.to_string();
    if context.config.is_declared_share_host(&key) {
        return true;
    }
    match coordinator::share_hosts(&context.dirs.data) {
        Ok(hosts) => hosts.iter().any(|h| h.id == key),
        Err(error) => {
            tracing::warn!(%error, "cannot read coordinator share hosts");
            false
        }
    }
}

pub(crate) fn disconnect_if_unpaired(context: &ServerContext, key: MachineId) {
    if !is_authorized_peer(context, key) {
        let _ = context.revoked.send(key);
    }
}

pub(crate) fn directly_authorized(config_dir: &Path, id: MachineId, extra: Option<&Path>) -> bool {
    peer_auth::file_contains_id(&config_dir.join(AUTHORIZED_KEYS), id)
        || extra.is_some_and(|path| peer_auth::file_contains_id(path, id))
}

pub(crate) fn direct_devices(config_dir: &Path, extra: Option<&Path>) -> Vec<PairedDevice> {
    let primary = config_dir.join(AUTHORIZED_KEYS);
    let mut devices = Vec::new();
    for (path, declared) in [(Some(primary.as_path()), false), (extra, true)] {
        let Some(path) = path else { continue };
        for (key, name) in peer_auth::read_keys(path)
            .lines()
            .filter_map(peer_auth::parse_key_line)
        {
            devices.push(PairedDevice {
                id: key.to_string(),
                name: name.to_owned(),
                declared,
            });
        }
    }
    devices
}

pub(crate) fn list_devices(context: &ServerContext) -> io::Result<Vec<PairedDevice>> {
    let members =
        coordinator::effective_list(&context.dirs.data, &context.config.declared_members)?;
    let mut devices = direct_devices(
        &context.dirs.config,
        context.config.authorized_keys_file.as_deref(),
    );
    devices.extend(members.into_iter().map(|m| PairedDevice {
        id: m.id,
        name: m.name,
        declared: m.declared,
    }));
    // A writable grant must never hide an operator's non-removable grant.
    let mut positions = std::collections::HashMap::new();
    let mut unique = Vec::new();
    for device in devices {
        if let Some(&index) = positions.get(&device.id) {
            if device.declared {
                unique[index] = device;
            }
        } else {
            positions.insert(device.id.clone(), unique.len());
            unique.push(device);
        }
    }
    Ok(unique)
}

pub fn remove(config_dir: &Path, id: MachineId) -> io::Result<bool> {
    peer_auth::remove_authorized(config_dir, id)
}

pub fn append_authorized(config_dir: &Path, id: MachineId, name: &str) -> io::Result<()> {
    peer_auth::append_authorized(config_dir, id, name).map(|_| ())
}

/// Leave may drop the roster grant only after the direct grant is durable.
/// A retry can see the key even if the previous directory sync failed.
pub(crate) fn retain_direct_grant(
    config_dir: &Path,
    id: MachineId,
    name: &str,
    extra: Option<&Path>,
) -> io::Result<()> {
    if !directly_authorized(config_dir, id, extra) {
        peer_auth::append_authorized(config_dir, id, name)?;
    }
    peer_auth::sync_dir(config_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(byte: u8) -> MachineId {
        iroh::SecretKey::from_bytes(&[byte; 32]).public()
    }

    #[test]
    fn paired_and_operator_keys_both_authorize() {
        let config_dir = tempfile::tempdir().unwrap();
        let extra = config_dir.path().join("operator-keys");
        let (paired, declared, stranger) = (id(1), id(2), id(3));
        append_authorized(config_dir.path(), paired, "laptop").unwrap();
        std::fs::write(&extra, format!("# nix\n{declared} desktop\n")).unwrap();

        let dir = config_dir.path();
        let missing = dir.join("missing");
        assert!(is_authorized(dir, dir, paired, Some(&extra)));
        assert!(is_authorized(dir, dir, declared, Some(&extra)));
        assert!(!is_authorized(dir, dir, declared, None));
        assert!(!is_authorized(dir, dir, stranger, Some(&extra)));
        assert!(is_authorized(dir, dir, paired, Some(&missing)));
        assert!(!is_authorized(dir, dir, stranger, Some(&missing)));
    }
}
