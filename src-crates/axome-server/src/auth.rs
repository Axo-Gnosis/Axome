use crate::{context::ServerContext, coordinator};
use axome_client::{parse_id, MachineId};
use axome_protocol::machines::PairedDevice;
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
};

const AUTHORIZED_KEYS: &str = "authorized_keys";
/// `extra` is an operator-managed key file (e.g. from the NixOS module) that is
/// read-only to the server; pairing only edits the config-dir file.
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
        Ok(members) => members.iter().any(|m| m.id == key),
        Err(error) => {
            tracing::warn!(%error, "cannot read coordinator roster");
            false
        }
    };
    member
        || directly_authorized(config_dir, id, extra)
        || crate::membership::authorized(data_dir, &key)
}

pub(crate) fn disconnect_if_unpaired(context: &ServerContext, key: MachineId) {
    if !is_authorized(
        &context.dirs.config,
        &context.dirs.data,
        key,
        context.config.authorized_keys_file.as_deref(),
    ) {
        let _ = context.revoked.send(key);
    }
}

pub(crate) fn directly_authorized(config_dir: &Path, id: MachineId, extra: Option<&Path>) -> bool {
    file_contains_id(&config_dir.join(AUTHORIZED_KEYS), id)
        || extra.is_some_and(|path| file_contains_id(path, id))
}

fn read_keys(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "failed to read authorized keys file");
            String::new()
        }
    }
}

fn parse_key(line: &str) -> Option<(MachineId, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let value = line.split_whitespace().next()?;
    match parse_id(value) {
        Ok(key) => Some((key, line[value.len()..].trim())),
        Err(error) => {
            tracing::warn!(id = value, %error, "skipping invalid authorized key");
            None
        }
    }
}

pub(crate) fn file_contains_id(path: &Path, id: MachineId) -> bool {
    read_keys(path)
        .lines()
        .filter_map(parse_key)
        .any(|(key, _)| key == id)
}

pub(crate) fn direct_devices(config_dir: &Path, extra: Option<&Path>) -> Vec<PairedDevice> {
    let primary = config_dir.join(AUTHORIZED_KEYS);
    let mut devices = Vec::new();
    for (path, declared) in [(Some(primary.as_path()), false), (extra, true)] {
        let Some(path) = path else { continue };
        for (key, name) in read_keys(path).lines().filter_map(parse_key) {
            devices.push(PairedDevice {
                id: key.to_string(),
                name: name.to_owned(),
                declared,
            });
        }
    }
    devices
}

pub fn list(
    config_dir: &Path,
    data_dir: &Path,
    extra: Option<&Path>,
) -> io::Result<Vec<PairedDevice>> {
    let members = coordinator::list(data_dir)?;
    let mut devices = direct_devices(config_dir, extra);
    devices.extend(members.into_iter().map(|m| PairedDevice {
        id: m.id,
        name: m.name,
        declared: false,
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

fn editable_keys(config_dir: &Path) -> io::Result<String> {
    let path = config_dir.join(AUTHORIZED_KEYS);
    // Atomic replacement must not silently detach an operator-managed link.
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => fs::read_to_string(path),
        Ok(_) => Err(io::Error::other("authorized_keys must be a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn replace_keys(config_dir: &Path, contents: &str) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(config_dir)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(config_dir.join(AUTHORIZED_KEYS))?;
    Ok(())
}

pub fn remove(config_dir: &Path, id: MachineId) -> io::Result<bool> {
    let contents = editable_keys(config_dir)?;
    let kept: String = contents
        .split_inclusive('\n')
        .filter(|line| !parse_key(line).is_some_and(|(key, _)| key == id))
        .collect();
    if kept.len() == contents.len() {
        return Ok(false);
    }
    replace_keys(config_dir, &kept)?;
    coordinator::sync_committed_dir(config_dir);
    Ok(true)
}

fn append_key(config_dir: &Path, id: MachineId, name: &str) -> io::Result<()> {
    fs::create_dir_all(config_dir)?;
    let mut contents = editable_keys(config_dir)?;
    // Hand-edited files need not end with a newline. Never merge two grants.
    if !contents.is_empty() && !contents.ends_with('\n') {
        contents.push('\n');
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join("-");
    let name = if name.is_empty() { "unnamed" } else { &name };
    contents.push_str(&format!("{id} {name}\n"));
    replace_keys(config_dir, &contents)
}

pub fn append_authorized(config_dir: &Path, id: MachineId, name: &str) -> io::Result<()> {
    append_key(config_dir, id, name)?;
    coordinator::sync_committed_dir(config_dir);
    Ok(())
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
        append_key(config_dir, id, name)?;
    }
    coordinator::sync_dir(config_dir)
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
        fs::write(&extra, format!("# nix\n{declared} desktop\n")).unwrap();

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
