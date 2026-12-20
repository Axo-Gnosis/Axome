use crate::ClientError;
use ed25519_dalek::{
    pkcs8::{spki::der::pem::LineEnding, DecodePrivateKey, EncodePrivateKey},
    SigningKey,
};
use iroh::SecretKey;
use rustls::pki_types::{pem::PemObject, PrivateKeyDer};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub type MachineId = iroh::EndpointId;

pub fn parse_id(id: &str) -> Result<MachineId, ClientError> {
    let invalid =
        || ClientError::Identity("expected a 64-character lowercase hex machine id".into());
    if id.len() != 64
        || id
            .bytes()
            .any(|b| !b.is_ascii_hexdigit() || b.is_ascii_uppercase())
    {
        return Err(invalid());
    }
    id.parse().map_err(|_| invalid())
}

pub struct Identity {
    secret: SecretKey,
}

impl Identity {
    /// Load a persisted identity, or atomically create one when absent.
    pub fn load_or_generate(dir: &Path, stem: &str) -> Result<Self, ClientError> {
        validate_stem(stem)?;
        secure_directory(dir)?;

        let identity_path = dir.join(format!("{stem}.pem"));
        if entry_exists(&identity_path)? {
            return load_existing(&identity_path);
        }

        let temporary = generate(dir, stem)?;
        match publish(&temporary.0, &identity_path) {
            Ok(()) => sync_directory(dir)?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                return load_existing(&identity_path);
            }
            Err(error) => {
                return Err(ClientError::identity(
                    format!("cannot create identity file {}", identity_path.display()),
                    error,
                ));
            }
        }
        load_existing(&identity_path)
    }

    /// Load a provisioned identity (e.g. a sops/agenix secret), never
    /// generating or modifying it.
    pub fn load(path: &Path) -> Result<Self, ClientError> {
        load_existing(path)
    }

    /// Write a new identity to `path` without overwriting, like `ssh-keygen -f`.
    pub fn create(path: &Path) -> Result<Self, ClientError> {
        let stem = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                ClientError::Identity(format!("invalid identity path {}", path.display()))
            })?;
        let dir = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let temporary = generate(dir, stem)?;
        publish(&temporary.0, path).map_err(|error| {
            ClientError::identity(
                format!(
                    "cannot create identity file {} without overwriting existing data",
                    path.display()
                ),
                error,
            )
        })?;
        sync_directory(dir)?;
        load_existing(path)
    }

    pub fn id(&self) -> MachineId {
        self.secret.public()
    }

    pub(crate) fn secret(&self) -> SecretKey {
        self.secret.clone()
    }
}

fn validate_stem(stem: &str) -> Result<(), ClientError> {
    let mut components = Path::new(stem).components();
    if matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none() {
        Ok(())
    } else {
        Err(ClientError::Identity(format!(
            "identity stem must be one path component: {stem:?}"
        )))
    }
}

fn generate(dir: &Path, stem: &str) -> Result<TemporaryFile, ClientError> {
    let secret = SecretKey::generate();
    let contents = SigningKey::from_bytes(&secret.to_bytes())
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|error| ClientError::identity("encode Ed25519 key", error))?;

    let temporary = TemporaryFile(write_temp(dir, stem, contents.as_bytes())?);
    // Restore owner access stripped by umask before making the file visible.
    set_mode(&temporary.0, 0o600)?;
    Ok(temporary)
}

/// Follows symlinks so provisioned secrets can be linked into place, and like
/// ssh refuses a key other users can read instead of silently fixing it.
fn load_existing(identity_path: &Path) -> Result<Identity, ClientError> {
    require_private_file(identity_path)?;

    let key = PrivateKeyDer::from_pem_file(identity_path).map_err(|error| {
        ClientError::Identity(format!(
            "cannot read identity key {}: {error}",
            identity_path.display()
        ))
    })?;

    let signing = SigningKey::from_pkcs8_der(key.secret_der()).map_err(|error| {
        ClientError::Identity(format!(
            "identity key {} is not an Ed25519 key: {error}",
            identity_path.display()
        ))
    })?;
    Ok(Identity {
        secret: SecretKey::from_bytes(&signing.to_bytes()),
    })
}

fn entry_exists(path: &Path) -> Result<bool, ClientError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(ClientError::Identity(format!(
            "cannot inspect identity path {}: {error}",
            path.display()
        ))),
    }
}
fn require_private_file(path: &Path) -> Result<(), ClientError> {
    let metadata = fs::metadata(path).map_err(|error| {
        ClientError::Identity(format!(
            "cannot inspect identity file {}: {error}",
            path.display()
        ))
    })?;
    if !metadata.file_type().is_file() {
        return Err(ClientError::Identity(format!(
            "identity path {} is not a regular file",
            path.display()
        )));
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(ClientError::Identity(format!(
            "identity file {} is accessible by other users; chmod 600 it",
            path.display()
        )));
    }
    Ok(())
}

fn secure_directory(dir: &Path) -> Result<(), ClientError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|error| {
            ClientError::Identity(format!(
                "cannot create identity directory {}: {error}",
                dir.display()
            ))
        })?;
    set_mode(dir, 0o700)
}

fn write_temp(dir: &Path, stem: &str, contents: &[u8]) -> Result<PathBuf, ClientError> {
    for _ in 0..128 {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{stem}.pem.tmp-{}-{sequence}", std::process::id()));
        let mut file = match open_new(&path, 0o600) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(ClientError::Identity(format!(
                    "cannot create temporary identity file {}: {error}",
                    path.display()
                )))
            }
        };
        if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(ClientError::Identity(format!(
                "cannot write temporary identity file {}: {error}",
                path.display()
            )));
        }
        return Ok(path);
    }
    Err(ClientError::Identity(
        "cannot allocate a temporary identity filename".to_string(),
    ))
}

fn publish(source: &Path, destination: &Path) -> io::Result<()> {
    fs::hard_link(source, destination)
}

fn open_new(path: &Path, mode: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(mode);
    options.open(path)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), ClientError> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
        ClientError::Identity(format!(
            "cannot secure identity path {}: {error}",
            path.display()
        ))
    })
}

fn sync_directory(dir: &Path) -> Result<(), ClientError> {
    File::open(dir)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| {
            ClientError::Identity(format!(
                "cannot persist identity directory {}: {error}",
                dir.display()
            ))
        })
}

struct TemporaryFile(PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, Barrier},
        thread,
    };

    #[test]
    fn machine_id_round_trip_requires_lowercase_hex() {
        let id = SecretKey::generate().public();
        assert_eq!(parse_id(&id.to_string()).unwrap(), id);
        for value in ["ab".repeat(31), "AB".repeat(32), "zz".repeat(32)] {
            assert!(parse_id(&value).is_err());
        }
    }

    #[test]
    fn identity_is_stable_and_secure() {
        let directory = tempfile::tempdir().unwrap();
        let first = Identity::load_or_generate(directory.path(), "fixture").unwrap();
        let second = Identity::load_or_generate(directory.path(), "fixture").unwrap();
        assert_eq!(first.id(), second.id());

        assert_eq!(
            fs::metadata(directory.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(directory.path().join("fixture.pem"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn corrupt_identity_is_never_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let identity_path = directory.path().join("fixture.pem");
        fs::write(&identity_path, b"keep this identity").unwrap();
        assert!(Identity::load_or_generate(directory.path(), "fixture").is_err());
        assert_eq!(fs::read(identity_path).unwrap(), b"keep this identity");
    }

    #[test]
    fn concurrent_generation_keeps_one_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = Arc::new(directory.path().to_owned());
        let barrier = Arc::new(Barrier::new(8));
        let threads = (0..8)
            .map(|_| {
                let path = Arc::clone(&path);
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    Identity::load_or_generate(&path, "fixture").unwrap().id()
                })
            })
            .collect::<Vec<_>>();
        let ids = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        assert!(ids.iter().all(|value| *value == ids[0]));
    }

    #[test]
    fn provisioned_identity_loads_through_symlink_only_when_private() {
        let directory = tempfile::tempdir().unwrap();
        let secret = directory.path().join("secret.pem");
        let created = Identity::create(&secret).unwrap();
        assert!(Identity::create(&secret).is_err(), "overwrote an identity");

        let config = directory.path().join("config");
        fs::create_dir(&config).unwrap();
        std::os::unix::fs::symlink(&secret, config.join("fixture.pem")).unwrap();
        let linked = Identity::load_or_generate(&config, "fixture").unwrap();
        assert_eq!(linked.id(), created.id());

        fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Identity::load(&secret).is_err());
        assert_eq!(
            fs::metadata(&secret).unwrap().permissions().mode() & 0o777,
            0o644,
            "loading must not modify a provisioned file"
        );
    }

    // A provisioned link whose secret is not decrypted yet must fail, not be
    // replaced by a fresh identity with a different id.
    #[test]
    fn dangling_identity_link_is_never_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let link = directory.path().join("fixture.pem");
        std::os::unix::fs::symlink(directory.path().join("not-yet-decrypted"), &link).unwrap();
        assert!(Identity::load_or_generate(directory.path(), "fixture").is_err());
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }
}
