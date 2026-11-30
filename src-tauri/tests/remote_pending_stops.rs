use crate::common;

use axome_core::{
    errors::ApiError, services::app_state_kv::AppStateKvService, Host, HostDirs, HostOptions,
};
use axome_lib::{host_events::DesktopEvent, router::WorkspaceRouter};
use axome_remote::Identity;
use serde_json::{json, Value};
use std::{collections::HashSet, fs, sync::Arc, time::Duration};
use tempfile::tempdir;

const PENDING_STOPS_KEY: &str = "remote:pendingStops";

/// The retry loop resolves a stop's server by name and reads an unknown name
/// as "run gone". A rename must carry queued stops along, and a removal must
/// wait for them, or the remote process is orphaned.
#[test]
fn pending_stops_follow_remote_renames() -> anyhow::Result<()> {
    let Some(_) =
        common::isolated_home("remote_pending_stops::pending_stops_follow_remote_renames")
    else {
        return Ok(());
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let temporary = tempdir()?;

            let fingerprint = Identity::load_or_generate(temporary.path(), "server")?.fingerprint();
            let dirs = HostDirs::under(temporary.path());
            fs::create_dir_all(&dirs.config)?;
            fs::write(
                dirs.settings_path(),
                json!({"remotes": {
                    "old": {
                        "address": "axome-unreachable.invalid:7420",
                        "fingerprint": fingerprint.to_string(),
                    }
                }})
                .to_string(),
            )?;
            let host = Arc::new(Host::new(
                HostOptions::new(dirs, "test.db"),
                Arc::new(|_| Ok(())),
            )?);
            let router = WorkspaceRouter::new(Arc::clone(&host));

            router.queue_stop_for_test("old", "orphan-run");
            router.change_remote("old", Some("new")).await?;
            let expected = HashSet::from([("new".to_owned(), "orphan-run".to_owned())]);
            assert_eq!(router.pending_stops_for_test(), expected);
            assert_eq!(
                WorkspaceRouter::new(Arc::clone(&host)).pending_stops_for_test(),
                expected,
                "the rename must reach the persisted stops"
            );

            let removed = router.change_remote("new", None).await;
            assert!(
                matches!(removed, Err(ApiError::InvalidArgument(_))),
                "removing a remote with a pending stop must be refused, got {removed:?}"
            );
            assert_eq!(router.pending_stops_for_test(), expected);
            Ok(())
        })
}

#[test]
fn pending_stops_keep_equal_run_ids_on_different_hosts() -> anyhow::Result<()> {
    let Some(_) = common::isolated_home(
        "remote_pending_stops::pending_stops_keep_equal_run_ids_on_different_hosts",
    ) else {
        return Ok(());
    };
    let temporary = tempdir()?;
    let host = Arc::new(Host::new(
        HostOptions::new(HostDirs::under(temporary.path()), "test.db"),
        Arc::new(|_| Ok(())),
    )?);
    let router = WorkspaceRouter::new(Arc::clone(&host));

    router.queue_stop_for_test("first", "orphan-run");
    router.queue_stop_for_test("second", "orphan-run");
    let expected = HashSet::from([
        ("first".to_owned(), "orphan-run".to_owned()),
        ("second".to_owned(), "orphan-run".to_owned()),
    ]);
    assert_eq!(router.pending_stops_for_test(), expected);
    drop(router);
    assert_eq!(
        WorkspaceRouter::new(host).pending_stops_for_test(),
        expected
    );
    Ok(())
}

#[test]
fn mixed_legacy_queue_survives_restart_offline_retry_and_new_write() -> anyhow::Result<()> {
    let Some(_) = common::isolated_home(
        "remote_pending_stops::mixed_legacy_queue_survives_restart_offline_retry_and_new_write",
    ) else {
        return Ok(());
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let temporary = tempdir()?;
            let dirs = HostDirs::under(temporary.path());
            let fingerprint = Identity::load_or_generate(temporary.path(), "server")?.fingerprint();
            fs::create_dir_all(&dirs.config)?;
            fs::write(
                dirs.settings_path(),
                json!({"remotes": {
                    "offline": {
                        "address": "axome-unreachable.invalid:7420",
                        "fingerprint": fingerprint.to_string(),
                    }
                }})
                .to_string(),
            )?;
            let open_host = || {
                Host::new(HostOptions::new(dirs.clone(), "test.db"), Arc::new(|_| Ok(())))
            };
            let legacy = json!({
                "server": "offline", "run_id": "session", "kind": "session",
                "workbench": "/repo", "controller_token": "old-token"
            });
            let task = json!({"server": "offline", "run_id": "task", "kind": "task", "folder_path": "/repo"});
            let shell = json!({"server": "offline", "run_id": "shell", "kind": "shell"});
            let unreadable = json!({"server": "offline", "run_id": "bad", "kind": "task", "folder_path": 10});
            {
                let host = open_host()?;
                AppStateKvService::put_json(
                    host.db.write().conn(),
                    PENDING_STOPS_KEY,
                    &[&legacy, &task, &shell, &unreadable],
                )
                .map_err(anyhow::Error::msg)?;
            }

            let host = Arc::new(open_host()?);
            let (status, mut errors) = tokio::sync::mpsc::unbounded_channel();
            let router = WorkspaceRouter::with_events(
                Arc::clone(&host),
                Arc::new(move |event| {
                    if matches!(event, DesktopEvent::RemoteStatus { server, state, .. } if server == "offline" && state == "error") {
                        let _ = status.send(());
                    }
                    Ok(())
                }),
            );
            let assert_records = |expected: &[&Value]| -> anyhow::Result<()> {
                let records: Vec<Value> = AppStateKvService::get_json(host.db.read().conn(), PENDING_STOPS_KEY)
                    .map_err(anyhow::Error::msg)?
                    .expect("pending stops key");
                assert_eq!(records.len(), expected.len());
                for record in expected {
                    assert!(records.contains(record), "missing record: {record}");
                }
                Ok(())
            };
            let mut expected = HashSet::from([
                ("offline".to_owned(), "task".to_owned()),
                ("offline".to_owned(), "shell".to_owned()),
            ]);
            assert_eq!(router.pending_stops_for_test(), expected);
            assert_records(&[&task, &shell, &unreadable])?;

            router.retry_pending_stops();
            for _ in 0..expected.len() {
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(15), errors.recv()).await?,
                    Some(())
                );
            }
            assert_eq!(router.pending_stops_for_test(), expected);

            assert!(matches!(
                router.shell_stop("new".into(), "axome://offline/new-folder".into()).await,
                Err(ApiError::Remote(_))
            ));
            let new = json!({"server": "offline", "run_id": "new", "kind": "shell", "folder_path": "/new-folder"});
            assert_records(&[&task, &shell, &unreadable, &new])?;
            expected.insert(("offline".to_owned(), "new".to_owned()));
            drop(router);
            assert_eq!(
                WorkspaceRouter::new(Arc::new(open_host()?)).pending_stops_for_test(),
                expected
            );
            Ok(())
        })
}

#[test]
fn unreadable_queue_is_not_overwritten_by_a_new_stop() -> anyhow::Result<()> {
    let Some(_) = common::isolated_home(
        "remote_pending_stops::unreadable_queue_is_not_overwritten_by_a_new_stop",
    ) else {
        return Ok(());
    };
    let temporary = tempdir()?;
    let host = Arc::new(Host::new(
        HostOptions::new(HostDirs::under(temporary.path()), "test.db"),
        Arc::new(|_| Ok(())),
    )?);
    for corrupt in [r#"{"not":"an array"}"#, "[{\"kind\":"] {
        AppStateKvService::put(host.db.write().conn(), PENDING_STOPS_KEY, corrupt)
            .map_err(anyhow::Error::msg)?;
        let router = WorkspaceRouter::new(Arc::clone(&host));
        router.queue_stop_for_test("offline", "new");
        assert_eq!(router.pending_stops_for_test().len(), 1);
        assert_eq!(
            AppStateKvService::get(host.db.read().conn(), PENDING_STOPS_KEY)
                .map_err(anyhow::Error::msg)?
                .as_deref(),
            Some(corrupt)
        );
    }
    Ok(())
}
