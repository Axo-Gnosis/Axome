use crate::common;
use axome_lib::{
    host_events::DesktopEvent,
    router::{LocalServiceStatus, WorkspaceRouter},
};
use axome_protocol::local::HostDirs;
use std::{fs, path::Path, time::Duration};
use tempfile::tempdir;
use tokio::time::timeout;

/// Tauri builds the router inside `setup`, which runs on the main thread with
/// no Tokio runtime. Binding a QUIC socket there panics, so construction must
/// stay runtime-free. Deliberately not a `#[tokio::test]`.
#[test]
fn router_constructs_without_a_tokio_runtime() -> anyhow::Result<()> {
    let temporary = tempdir()?;
    let dirs = HostDirs::under(temporary.path());
    let router = WorkspaceRouter::new(dirs.clone());
    assert!(router.server_for_run("no-such-run").is_none());
    assert_eq!(router.local_service_status(), LocalServiceStatus::Starting);
    assert!(!dirs.data.exists());
    Ok(())
}

async fn watch_two_windows(router: &WorkspaceRouter, repo: &Path) -> anyhow::Result<String> {
    common::init_repo(repo)?;
    let folder = repo.canonicalize()?.to_string_lossy().into_owned();
    router.claim_folder(folder.clone()).await?;
    for (owner, dir) in [("first", "src"), ("second", "tests")] {
        fs::create_dir(repo.join(dir))?;
        router
            .files_watch_dirs(owner.into(), folder.clone(), vec![dir.into()])
            .await?;
    }
    Ok(folder)
}

#[tokio::test(flavor = "multi_thread")]
async fn local_window_watches_keep_both_owners() -> anyhow::Result<()> {
    let Some(home) = common::isolated_home("router_startup::local_window_watches_keep_both_owners")
    else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let service = common::start_service(&dirs).await?;
    let (router, mut events) = common::router(&dirs);
    let repo = home.join("repo");
    let folder = watch_two_windows(&router, &repo).await?;
    for dir in ["src", "tests"] {
        common::probe_file_watch(&mut events, &repo, &folder, dir).await?;
    }
    router.release_window("second");
    common::probe_file_watch(&mut events, &repo, &folder, "src").await?;
    drop(router);
    service.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn local_service_restart_replays_claims() -> anyhow::Result<()> {
    let Some(home) = common::isolated_home("router_startup::local_service_restart_replays_claims")
    else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let service = common::start_service(&dirs).await?;
    let (router, mut events) = common::router(&dirs);
    let repo = home.join("repo");
    let folder = watch_two_windows(&router, &repo).await?;
    common::probe_file_watch(&mut events, &repo, &folder, "src").await?;
    service.shutdown().await;
    let restarted = common::start_service(&dirs).await?;
    // No router calls: the event stream must reconnect and replay both owners.
    timeout(Duration::from_secs(15), async {
        let mut disconnected = false;
        loop {
            if let DesktopEvent::LocalServiceStatus(status) =
                events.recv().await.expect("event sink closed")
            {
                match status {
                    LocalServiceStatus::Reconnecting => disconnected = true,
                    LocalServiceStatus::Connected { .. } if disconnected => break,
                    _ => {}
                }
            }
        }
    })
    .await
    .expect("local service did not reconnect");
    for dir in ["src", "tests"] {
        common::probe_file_watch(&mut events, &repo, &folder, dir).await?;
    }
    drop(router);
    restarted.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_holds_local_autostart_until_retry() -> anyhow::Result<()> {
    let Some(home) =
        common::isolated_home("router_startup::stop_holds_local_autostart_until_retry")
    else {
        return Ok(());
    };
    let dirs = HostDirs::under(&home);
    let service = common::start_service(&dirs).await?;
    let (router, mut events) = common::router(&dirs);
    router.connect_local().await?;
    router.hold_local_autostart();
    service.shutdown().await;
    let stopped = LocalServiceStatus::Unavailable {
        message: "Axome service is stopped.".into(),
        can_start: true,
    };
    assert_eq!(router.local_service_status(), stopped);
    assert!(router.connect_local().await.is_err());
    assert_eq!(router.local_service_status(), stopped);

    // With AXOME_NO_AUTOSTART, a normal attempt reports NotRunning instead
    // of the explicit, retryable stop. No test invokes the user's systemd.
    router.retry_local();
    timeout(Duration::from_secs(5), async {
        loop {
            if let DesktopEvent::LocalServiceStatus(LocalServiceStatus::Unavailable {
                can_start: false,
                ..
            }) = events.recv().await.expect("event sink closed")
            {
                break;
            }
        }
    })
    .await
    .expect("retry did not clear the stop hold");
    Ok(())
}
