use crate::common;
use axome_lib::service::{ConnectMode, LocalService, LocalServiceStatus};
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
async fn a_stopped_service_starts_only_on_request() -> anyhow::Result<()> {
    let Some(home) =
        common::isolated("service_lifecycle::a_stopped_service_starts_only_on_request")
    else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let server = common::start_service(&dirs).await?;
    let service = Arc::new(LocalService::new(dirs.clone(), Arc::new(|_| Ok(()))));
    let (client, live) = service.connect(ConnectMode::Discover).await?;
    client.service_quit().await?;
    timeout(Duration::from_secs(5), server.quit_requested()).await?;
    server.shutdown().await;
    timeout(Duration::from_secs(5), client.closed()).await?;
    drop((client, live));
    assert_eq!(service.status(), LocalServiceStatus::Reconnecting);
    assert!(!dirs.service_endpoint_path().exists());
    // The reconnect timer only discovers: the gate offers a start.
    assert!(service.connect(ConnectMode::Discover).await.is_err());
    assert_eq!(
        service.status(),
        LocalServiceStatus::Unavailable {
            message: "Axome service is not running. Retry starts it.".into(),
            can_start: true,
        }
    );
    // Retry takes the start path, which isolation disables (AXOME_NO_AUTOSTART).
    assert!(service.connect(ConnectMode::Retry).await.is_err());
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
async fn a_stale_connection_does_not_undo_a_reconnect() -> anyhow::Result<()> {
    let Some(home) =
        common::isolated("service_lifecycle::a_stale_connection_does_not_undo_a_reconnect")
    else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let server = common::start_service(&dirs).await?;
    let service = Arc::new(LocalService::new(dirs.clone(), Arc::new(|_| Ok(()))));
    let (first, stale) = service.connect(ConnectMode::Bootstrap).await?;
    server.shutdown().await;
    timeout(Duration::from_secs(5), first.closed()).await?;
    let restarted = common::start_service(&dirs).await?;
    let (next, live) = service.connect(ConnectMode::Discover).await?;
    assert_eq!(
        next.server_config_get().await?.machine_id,
        restarted.id.to_string()
    );
    // The old pipe notices its drop only now; the newer connection stands.
    drop((first, stale));
    assert!(matches!(service.status(), LocalServiceStatus::Connected));
    next.close();
    drop(live);
    assert_eq!(service.status(), LocalServiceStatus::Reconnecting);
    restarted.shutdown().await;
    Ok(())
}
