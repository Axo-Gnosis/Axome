use axome_client::MachineId;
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

    pub fn publish(&self, local: SocketAddr, id: MachineId) -> anyhow::Result<()> {
        let service = ServiceEndpoint {
            pid: std::process::id(),
            protocol: std::str::from_utf8(ALPN)?.into(),
            address: local.to_string(),
            id: id.to_string(),
            managed: started_by_user_manager(),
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

/// True when this process is the main process of a unit of the per-user
/// systemd manager, the only scope `systemctl --user restart` can reach.
pub(crate) fn started_by_user_manager() -> bool {
    let var = |name| std::env::var(name).ok();
    is_user_unit_main(
        var("SYSTEMD_EXEC_PID").as_deref(),
        var("MANAGERPID").as_deref(),
        std::process::id(),
    )
}

/// Per systemd.exec(5): `SYSTEMD_EXEC_PID` is the pid systemd executed
/// directly; children of another unit (a shell in an Axome terminal) inherit
/// it with a different pid, which `INVOCATION_ID` alone cannot tell apart.
/// `MANAGERPID` is set only for processes spawned by a per-user manager, so it
/// tells a user unit from a system unit (e.g. the NixOS module's), which the
/// desktop's `systemctl --user` cannot restart.
fn is_user_unit_main(exec_pid: Option<&str>, manager_pid: Option<&str>, own: u32) -> bool {
    let pid = |value: Option<&str>| value.and_then(|value| value.parse::<u32>().ok());
    pid(exec_pid) == Some(own) && pid(manager_pid).is_some_and(|pid| pid != 0)
}

impl Drop for Instance {
    fn drop(&mut self) {
        // The lock is still held here, so we never unlink a successor's endpoint.
        if let Err(error) = self.remove_endpoint() {
            tracing::error!(%error, path = %self.endpoint.display(), "failed to remove service endpoint");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_user_unit_main;

    #[test]
    fn managed_only_as_main_process_of_a_user_unit() {
        let own = 4242;
        // Main process of a user unit.
        assert!(is_user_unit_main(Some("4242"), Some("1000"), own));
        // System unit: no per-user manager.
        assert!(!is_user_unit_main(Some("4242"), None, own));
        assert!(!is_user_unit_main(Some("4242"), Some("0"), own));
        assert!(!is_user_unit_main(Some("4242"), Some("x"), own));
        // Inherited from another unit, or started by hand.
        assert!(!is_user_unit_main(Some("17"), Some("1000"), own));
        assert!(!is_user_unit_main(None, Some("1000"), own));
    }
}
