use crate::{parse_id, transport::loopback_endpoint, Identity, RemoteClient, RemoteError};
use axome_protocol::{
    local::{HostDirs, ServiceEndpoint, SERVICE_UNIT},
    rpc::ALPN,
};
use iroh::{EndpointAddr, TransportAddr};
use std::{
    fs::{self, File, TryLockError},
    future::Future,
    io::{self, ErrorKind},
    process::{Command, Output},
    time::Duration,
};
use tokio::time::{sleep, timeout};

#[derive(Debug, thiserror::Error)]
pub enum LocalServiceError {
    #[error("Axome service is not running.")]
    NotRunning,
    #[error("Axome service uses an incompatible protocol ({service_protocol}).")]
    Incompatible { service_protocol: String },
    #[error("Axome service is not running. Start it with: axome-server serve")]
    NoUnit { detail: String },
    #[error("Timed out waiting for the Axome service to start.")]
    StartTimedOut,
    #[error("Could not connect to the Axome service: {0}")]
    Connect(#[from] RemoteError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn check_protocol(service: &ServiceEndpoint) -> Result<(), LocalServiceError> {
    if service.protocol.as_bytes() != ALPN {
        return Err(LocalServiceError::Incompatible {
            service_protocol: service.protocol.clone(),
        });
    }
    Ok(())
}

fn missing_service(error: io::Error) -> LocalServiceError {
    match error.kind() {
        ErrorKind::NotFound => LocalServiceError::NotRunning,
        _ => error.into(),
    }
}

/// The live service's endpoint, compatible with this client.
pub fn discover(dirs: &HostDirs) -> Result<ServiceEndpoint, LocalServiceError> {
    let service = discover_running(dirs)?;
    check_protocol(&service)?;
    Ok(service)
}

/// The live service's endpoint whatever protocol it speaks, for managing it
/// (restart, stop). Ignores a stale endpoint left behind after a crash.
pub fn discover_running(dirs: &HostDirs) -> Result<ServiceEndpoint, LocalServiceError> {
    let bytes = fs::read(dirs.service_endpoint_path()).map_err(missing_service)?;
    // Opened for writing: NFS emulates flock with POSIX locks, and an exclusive
    // POSIX lock on a read-only descriptor fails with EBADF.
    let lock = File::options()
        .write(true)
        .open(dirs.service_lock_path())
        .map_err(missing_service)?;
    match lock.try_lock() {
        Ok(()) => return Err(LocalServiceError::NotRunning), // dropping the file releases our probe
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    Ok(serde_json::from_slice(&bytes).map_err(io::Error::from)?)
}

pub async fn ensure_running(dirs: &HostDirs) -> Result<ServiceEndpoint, LocalServiceError> {
    match discover(dirs) {
        Err(LocalServiceError::NotRunning) => start(dirs).await,
        result => result,
    }
}

/// Start the service unit and wait for it to publish its endpoint.
/// `AXOME_NO_AUTOSTART=1` (development, tests) reports `NotRunning` instead.
pub async fn start(dirs: &HostDirs) -> Result<ServiceEndpoint, LocalServiceError> {
    if std::env::var("AXOME_NO_AUTOSTART").as_deref() == Ok("1") {
        return Err(LocalServiceError::NotRunning);
    }
    timeout(Duration::from_secs(15), async {
        let output = tokio::process::Command::from(systemctl("start", &[]))
            .kill_on_drop(true)
            .output()
            .await;
        check_unit(output)?;
        loop {
            match discover(dirs) {
                Err(LocalServiceError::NotRunning) => sleep(Duration::from_millis(100)).await,
                result => return result,
            }
        }
    })
    .await
    .map_err(|_| LocalServiceError::StartTimedOut)?
}

pub async fn connect(
    dirs: &HostDirs,
    service: &ServiceEndpoint,
) -> Result<RemoteClient, LocalServiceError> {
    check_protocol(service)?;
    let identity = Identity::load(&dirs.local_client_identity_path())?;
    let address = service
        .address
        .parse()
        .map_err(|error| RemoteError::transport("invalid service address", error))?;
    let addr = EndpointAddr::from_parts(parse_id(&service.id)?, [TransportAddr::Ip(address)]);
    let endpoint = loopback_endpoint(&identity, false).await?;
    let mut client = RemoteClient::connect(&endpoint, addr).await?;
    client.owned = Some(endpoint);
    Ok(client)
}

const LIFECYCLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Bound a lifecycle request (the connection check, quit). A healthy service
/// answers at once; a wedged one must not hang the caller's start or stop.
pub async fn lifecycle<T>(
    what: &str,
    request: impl Future<Output = Result<T, RemoteError>>,
) -> Result<T, RemoteError> {
    timeout(LIFECYCLE_TIMEOUT, request).await.map_err(|_| {
        RemoteError::Timeout(format!(
            "The Axome service did not answer {what} within {} seconds",
            LIFECYCLE_TIMEOUT.as_secs()
        ))
    })?
}

/// `systemctl --user <action> [extra...] axome-server.service`, with C locale
/// so `check_unit` can read its errors.
pub fn systemctl(action: &str, extra: &[&str]) -> Command {
    let mut command = Command::new("systemctl");
    command
        .env("LC_ALL", "C")
        .args(["--user", action])
        .args(extra)
        .arg(SERVICE_UNIT);
    command
}

fn check_unit(output: io::Result<Output>) -> Result<(), LocalServiceError> {
    let output = output.map_err(|error| match error.kind() {
        ErrorKind::NotFound => LocalServiceError::NoUnit {
            detail: error.to_string(),
        },
        _ => error.into(),
    })?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if output.status.code() == Some(5)
        || detail.contains("not found")
        || detail.contains("not loaded")
    {
        return Err(LocalServiceError::NoUnit { detail });
    }
    Err(io::Error::other(format!("systemctl failed ({}): {detail}", output.status)).into())
}

pub fn restart_unit() -> Result<(), LocalServiceError> {
    check_unit(systemctl("restart", &[]).output())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_requires_a_live_lock_before_checking_protocol() {
        let root = tempfile::tempdir().unwrap();
        let dirs = HostDirs::under(root.path());
        fs::create_dir(&dirs.data).unwrap();
        let lock = File::create(dirs.service_lock_path()).unwrap();
        assert!(matches!(
            discover(&dirs),
            Err(LocalServiceError::NotRunning)
        ));
        let mut service = ServiceEndpoint {
            pid: std::process::id(),
            protocol: "axome/1".into(),
            address: "127.0.0.1:7420".into(),
            id: "ab".repeat(32),
            managed: false,
        };
        let publish = |service: &ServiceEndpoint| {
            fs::write(
                dirs.service_endpoint_path(),
                serde_json::to_vec(service).unwrap(),
            )
            .unwrap()
        };
        publish(&service);
        assert!(matches!(
            discover(&dirs),
            Err(LocalServiceError::NotRunning)
        ));
        lock.try_lock().unwrap();
        assert!(
            matches!(discover(&dirs), Err(LocalServiceError::Incompatible { service_protocol }) if service_protocol == service.protocol)
        );
        service.protocol = std::str::from_utf8(ALPN).unwrap().into();
        publish(&service);
        assert_eq!(discover(&dirs).unwrap(), service);
    }
}
