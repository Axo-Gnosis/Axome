use axome_client::Fingerprint;
use axome_protocol::{
    local::{HostDirs, ServiceEndpoint},
    rpc::ALPN,
};
use std::{
    fmt,
    fs::{self, File, TryLockError},
    io,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct AlreadyRunning(Option<u32>);

impl fmt::Display for AlreadyRunning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Axome service is already running for this data directory"
        )?;
        if let Some(pid) = self.0 {
            write!(f, " (pid {pid})")?;
        }
        Ok(())
    }
}

impl std::error::Error for AlreadyRunning {}

pub(crate) struct Instance {
    _lock: File,
    endpoint: PathBuf,
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

impl Instance {
    pub fn acquire(dirs: &HostDirs) -> anyhow::Result<Self> {
        private_dir(&dirs.data)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dirs.service_lock_path())?;
        let endpoint = dirs.service_endpoint_path();
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let pid = fs::read(&endpoint)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<ServiceEndpoint>(&bytes).ok())
                    .map(|service| service.pid);
                return Err(AlreadyRunning(pid).into());
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let instance = Self {
            _lock: lock,
            endpoint,
        };
        instance.remove_endpoint()?;
        Ok(instance)
    }

    pub fn publish(&self, bound: SocketAddr, fingerprint: Fingerprint) -> anyhow::Result<()> {
        let address = if bound.ip().is_unspecified() || bound.ip().is_loopback() {
            format!("127.0.0.1:{}", bound.port())
        } else {
            bound.to_string()
        };
        let service = ServiceEndpoint {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            protocol: std::str::from_utf8(ALPN)?.into(),
            address,
            fingerprint: fingerprint.to_string(),
            managed: started_by_systemd(),
        };
        // NamedTempFile creates a private (0600) file next to the destination.
        let mut file = tempfile::NamedTempFile::new_in(self.endpoint.parent().unwrap())?;
        serde_json::to_writer(&mut file, &service)?;
        file.persist(&self.endpoint)?;
        Ok(())
    }

    fn remove_endpoint(&self) -> io::Result<()> {
        match fs::remove_file(&self.endpoint) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

/// systemd sets `SYSTEMD_EXEC_PID` to the unit's main process. Children of
/// another unit (a shell in an Axome terminal) inherit it with a different pid,
/// which `INVOCATION_ID` alone cannot tell apart.
pub(crate) fn started_by_systemd() -> bool {
    std::env::var("SYSTEMD_EXEC_PID")
        .ok()
        .and_then(|pid| pid.parse::<u32>().ok())
        == Some(std::process::id())
}

impl Drop for Instance {
    fn drop(&mut self) {
        // The lock is still held here, so we never unlink a successor's endpoint.
        if let Err(error) = self.remove_endpoint() {
            tracing::error!(%error, path = %self.endpoint.display(), "failed to remove service endpoint");
        }
    }
}
