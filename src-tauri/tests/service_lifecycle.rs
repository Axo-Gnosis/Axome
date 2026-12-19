use crate::common;
use axome_lib::service::{LocalService, LocalServiceStatus};
use axome_protocol::local::HostDirs;
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;

// Tauri setup runs on the main thread, before entering a Tokio runtime.
#[test]
fn constructs_without_a_runtime() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let service = LocalService::new(HostDirs::under(root.path()), Arc::new(|_| Ok(())));
    assert_eq!(service.status(), LocalServiceStatus::Starting);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_holds_autostart_until_retry() -> anyhow::Result<()> {
    let Some(home) = common::isolated_home("service_lifecycle::stop_holds_autostart_until_retry")
    else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let server = common::start_service(&dirs).await?;
    let service = LocalService::new(dirs.clone(), Arc::new(|_| Ok(())));
    service.stop().await?;
    timeout(Duration::from_secs(5), server.quit_requested()).await?;
    server.shutdown().await;
    assert!(!dirs.service_endpoint_path().exists());
    assert!(service.connect().await.is_err());
    assert_eq!(
        service.status(),
        LocalServiceStatus::Unavailable {
            message: "Axome service is stopped.".into(),
            can_start: true,
        }
    );
    // Isolated HOME disables systemd. Normal discovery now reports NotRunning.
    service.retry();
    assert_eq!(service.status(), LocalServiceStatus::Starting);
    assert!(service.connect().await.is_err());
    assert!(matches!(
        service.status(),
        LocalServiceStatus::Unavailable {
            can_start: false,
            ..
        }
    ));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnects_after_restart() -> anyhow::Result<()> {
    let Some(home) = common::isolated_home("service_lifecycle::reconnects_after_restart") else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let server = common::start_service(&dirs).await?;
    let service = LocalService::new(dirs.clone(), Arc::new(|_| Ok(())));
    let first = service.connect().await?;
    server.shutdown().await;
    timeout(Duration::from_secs(5), first.closed()).await?;
    let restarted = common::start_service(&dirs).await?;
    service.retry();
    let next = service.connect().await?;
    assert_eq!(
        next.server_config_get().await?.machine_id,
        restarted.fingerprint.id()
    );
    assert!(matches!(
        service.status(),
        LocalServiceStatus::Connected { .. }
    ));
    next.close();
    restarted.shutdown().await;
    Ok(())
}
