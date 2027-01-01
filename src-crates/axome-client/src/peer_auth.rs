//! Shared `authorized_keys`, single-use pairing token, and private atomic file storage.
//!
//! Used by both `axome-server` and `axome-share`.

use crate::{parse_id, MachineId};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub const AUTHORIZED_KEYS: &str = "authorized_keys";
pub const PAIRING_TOKEN: &str = "pairing-token";
pub const TOKEN_LIFETIME_SECONDS: u64 = 10 * 60;

/// Single-use pairing invitation stored in `pairing-token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingToken {
    pub token: String,
    pub expires_at: u64,
    #[serde(default)]
    pub join: bool,
}

/// Write `bytes` to `dir/name` via a `0o600` temp file in `dir`, syncing the file,
/// atomically renaming it into place, and optionally syncing `dir`.
pub fn atomic_write_private(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    sync_directory: bool,
) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(name))?;
    if sync_directory {
        sync_dir(dir)?;
    }
    Ok(())
}

/// Fsync a directory handle so renames or unlinks inside it are durable.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// Read an `authorized_keys` file, returning an empty string if missing or unreadable.
pub fn read_keys(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "failed to read authorized keys file");
            String::new()
        }
    }
}

/// Parse one `<64 hex id> [label]` line, ignoring blank lines and `#` comments.
pub fn parse_key_line(line: &str) -> Option<(MachineId, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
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

/// Return true if `path` contains a valid key entry matching `id`.
pub fn file_contains_id(path: &Path, id: MachineId) -> bool {
    read_keys(path)
        .lines()
        .filter_map(parse_key_line)
        .any(|(key, _)| key == id)
}

/// Read `<dir>/authorized_keys` for editing, refusing symlinks or non-regular files.
fn editable_keys(dir: &Path) -> io::Result<String> {
    let path = dir.join(AUTHORIZED_KEYS);
    // Atomic replacement must not silently detach an operator-managed link.
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => fs::read_to_string(path),
        Ok(_) => Err(io::Error::other("authorized_keys must be a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// Atomically replace `<dir>/authorized_keys` (`0o600`) and sync `dir`.
fn replace_keys(dir: &Path, contents: &str) -> io::Result<()> {
    atomic_write_private(dir, AUTHORIZED_KEYS, contents.as_bytes(), true)
}

/// Append `id` to `<dir>/authorized_keys` if not already present (symlink-safe, `0o600`, synced).
/// Returns `true` if a new line was appended, or `false` if `id` was already authorized.
pub fn append_authorized(dir: &Path, id: MachineId, name: &str) -> io::Result<bool> {
    fs::create_dir_all(dir)?;
    let mut contents = editable_keys(dir)?;
    if contents
        .lines()
        .filter_map(parse_key_line)
        .any(|(key, _)| key == id)
    {
        return Ok(false);
    }
    // Hand-edited files need not end with a newline. Never merge two grants.
    if !contents.is_empty() && !contents.ends_with('\n') {
        contents.push('\n');
    }
    let label = name.split_whitespace().collect::<Vec<_>>().join("-");
    let label = if label.is_empty() { "unnamed" } else { &label };
    contents.push_str(&format!("{id} {label}\n"));
    replace_keys(dir, &contents)?;
    Ok(true)
}

/// Remove all entries matching `id` from `<dir>/authorized_keys` (symlink-safe, `0o600`, synced).
/// Returns `true` if any line was removed.
pub fn remove_authorized(dir: &Path, id: MachineId) -> io::Result<bool> {
    let contents = editable_keys(dir)?;
    let kept: String = contents
        .split_inclusive('\n')
        .filter(|line| !parse_key_line(line).is_some_and(|(key, _)| key == id))
        .collect();
    if kept.len() == contents.len() {
        return Ok(false);
    }
    replace_keys(dir, &kept)?;
    Ok(true)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Write a fresh single-use 10-minute pairing token (`0o600`, synced), replacing any previous one.
pub fn write_pairing_token(dir: &Path, join: bool) -> io::Result<String> {
    fs::create_dir_all(dir)?;
    let token = Uuid::new_v4().simple().to_string();
    let pending = PendingToken {
        token: token.clone(),
        expires_at: now_unix_secs().saturating_add(TOKEN_LIFETIME_SECONDS),
        join,
    };
    let contents = serde_json::to_vec(&pending).map_err(io::Error::other)?;
    atomic_write_private(dir, PAIRING_TOKEN, &contents, true)?;
    Ok(token)
}

/// Validate and atomically consume the pending single-use pairing token.
///
/// Uses constant-time `blake3::Hash::eq`, verifies `join` and expiry, and removes
/// the file + syncs `dir` before returning `Ok(Some(pending))`.
pub fn consume_pairing_token(
    dir: &Path,
    presented: &str,
    join: bool,
) -> io::Result<Option<PendingToken>> {
    let path = dir.join(PAIRING_TOKEN);
    let contents = match fs::read(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let pending: PendingToken = match serde_json::from_slice(&contents) {
        Ok(pending) => pending,
        Err(_) => return Ok(None),
    };
    // `blake3::Hash::eq` uses constant-time comparison over fixed-length digests.
    let token_matches =
        blake3::hash(presented.as_bytes()) == blake3::hash(pending.token.as_bytes());
    if now_unix_secs() >= pending.expires_at || pending.join != join || !token_matches {
        return Ok(None);
    }
    fs::remove_file(path)?;
    // Sync directory before granting access so a crash cannot resurrect the token.
    sync_dir(dir)?;
    Ok(Some(pending))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(byte: u8) -> MachineId {
        iroh::SecretKey::from_bytes(&[byte; 32]).public()
    }

    #[test]
    fn authorized_keys_round_trip_dedups_and_rejects_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (id(1), id(2));
        fs::write(dir.path().join(AUTHORIZED_KEYS), format!("# hdr\n{a} box")).unwrap();

        assert!(!append_authorized(dir.path(), a, "duplicate").unwrap());
        assert!(append_authorized(dir.path(), b, "my  laptop").unwrap());

        let text = fs::read_to_string(dir.path().join(AUTHORIZED_KEYS)).unwrap();
        assert_eq!(text, format!("# hdr\n{a} box\n{b} my-laptop\n"));
        assert!(file_contains_id(&dir.path().join(AUTHORIZED_KEYS), a));
        assert!(file_contains_id(&dir.path().join(AUTHORIZED_KEYS), b));

        let mode = fs::metadata(dir.path().join(AUTHORIZED_KEYS))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        assert!(remove_authorized(dir.path(), b).unwrap());
        assert!(!remove_authorized(dir.path(), b).unwrap());
        assert_eq!(
            fs::read_to_string(dir.path().join(AUTHORIZED_KEYS)).unwrap(),
            format!("# hdr\n{a} box\n")
        );

        let sym_dir = tempfile::tempdir().unwrap();
        let target = sym_dir.path().join("target");
        fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, sym_dir.path().join(AUTHORIZED_KEYS)).unwrap();
        assert!(append_authorized(sym_dir.path(), a, "nope").is_err());
    }

    #[test]
    fn pairing_token_is_single_use_and_checks_join_and_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let token = write_pairing_token(dir.path(), true).unwrap();

        let mode = fs::metadata(dir.path().join(PAIRING_TOKEN))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        assert!(consume_pairing_token(dir.path(), "wrong", true)
            .unwrap()
            .is_none());
        assert!(consume_pairing_token(dir.path(), &token, false)
            .unwrap()
            .is_none());
        let consumed = consume_pairing_token(dir.path(), &token, true)
            .unwrap()
            .unwrap();
        assert_eq!(consumed.token, token);
        assert!(consumed.join);
        assert!(consume_pairing_token(dir.path(), &token, true)
            .unwrap()
            .is_none());

        // Expired token is rejected.
        let expired = PendingToken {
            token: "old".into(),
            expires_at: now_unix_secs().saturating_sub(1),
            join: false,
        };
        atomic_write_private(
            dir.path(),
            PAIRING_TOKEN,
            &serde_json::to_vec(&expired).unwrap(),
            true,
        )
        .unwrap();
        assert!(consume_pairing_token(dir.path(), "old", false)
            .unwrap()
            .is_none());
    }
}
