use crate::common;

use anyhow::Context;
use axome_core::{
    errors::ApiError,
    events::{EventSink, HostEvent},
    services::pty::{PtyView, PtyViewSubscriber, PtyWindow},
    Host,
};
use axome_lib::host_events::DesktopEvent;
use axome_lib::router::{Target, WorkspaceRouter};
use axome_protocol::{
    pty::{PtyEvent, PtyKind, PtyReplay},
    rpc::PtyCursor,
};
use axome_remote::Identity;
use axome_server::{serve, ServeOptions};
use serde_json::json;
use std::{fs, path::Path, sync::Arc, time::Duration};
use tempfile::tempdir;
use tokio::{sync::mpsc, time::timeout};

#[derive(Debug)]
enum PtyDelivery {
    Output(Vec<u8>),
    Event(PtyEvent),
}

fn pty_sinks() -> (EventSink<PtyReplay>, mpsc::UnboundedReceiver<PtyDelivery>) {
    let (send, receive) = mpsc::unbounded_channel();
    let sink = Arc::new(move |frame| {
        let delivery = match frame {
            PtyReplay::Output { bytes, .. } => PtyDelivery::Output(bytes),
            PtyReplay::Event { event, .. } => PtyDelivery::Event(event),
            _ => return Ok(()),
        };
        send.send(delivery).map_err(|error| error.to_string())
    });
    (sink, receive)
}

async fn terminal_view(
    router: &WorkspaceRouter,
    run_id: &str,
    folder: &str,
    window: &str,
    launch: bool,
) -> (Result<u64, ApiError>, mpsc::UnboundedReceiver<PtyDelivery>) {
    let (sink, receive) = pty_sinks();
    let subscriber = PtyViewSubscriber {
        view: PtyView {
            window: PtyWindow::new(window.into()),
            id: "terminal".into(),
        },
        cursor: PtyCursor::default(),
        sink,
    };
    let result = if launch {
        router
            .shell_start(run_id.into(), folder.into(), None, 80, 24, subscriber)
            .await
    } else {
        router
            .pty_attach_view(
                run_id.into(),
                folder.into(),
                PtyKind::Shell { preset: None },
                80,
                24,
                subscriber,
            )
            .await
    };
    (result, receive)
}

async fn assert_replay_marker(
    receive: &mut mpsc::UnboundedReceiver<PtyDelivery>,
    marker: &[u8],
    expected: bool,
) {
    let replay = receive_through(receive, |event| matches!(event, PtyEvent::Synced { .. })).await;
    assert_eq!(
        output_bytes(&replay)
            .windows(marker.len())
            .any(|window| window == marker),
        expected,
        "shell replay must reflect whether the original process survived"
    );
}

async fn echo(
    router: &WorkspaceRouter,
    run_id: &str,
    attachment: (&str, u64),
    receive: &mut mpsc::UnboundedReceiver<PtyDelivery>,
    marker: &str,
) -> Vec<PtyDelivery> {
    router
        .run_write(
            run_id.into(),
            attachment.0.into(),
            attachment.1,
            format!("printf '{marker}\\n'\n").into_bytes(),
        )
        .await
        .expect("failed to write PTY marker");
    receive_output_until(receive, format!("{marker}\r\n").as_bytes()).await
}

async fn receive_output_until(
    receive: &mut mpsc::UnboundedReceiver<PtyDelivery>,
    needle: &[u8],
) -> Vec<PtyDelivery> {
    timeout(Duration::from_secs(15), async {
        let mut deliveries = Vec::new();
        let mut output = Vec::new();
        while !output.windows(needle.len()).any(|window| window == needle) {
            let delivery = receive.recv().await.expect("PTY delivery channel closed");
            if let PtyDelivery::Output(bytes) = &delivery {
                output.extend_from_slice(bytes);
            }
            deliveries.push(delivery);
        }
        deliveries
    })
    .await
    .expect("timed out waiting for PTY output")
}
async fn receive_through(
    receive: &mut mpsc::UnboundedReceiver<PtyDelivery>,
    done: fn(&PtyEvent) -> bool,
) -> Vec<PtyDelivery> {
    timeout(Duration::from_secs(15), async {
        let mut deliveries = Vec::new();
        loop {
            let delivery = receive.recv().await.expect("PTY delivery channel closed");
            let finished = matches!(&delivery, PtyDelivery::Event(event) if done(event));
            deliveries.push(delivery);
            if finished {
                return deliveries;
            }
        }
    })
    .await
    .expect("timed out waiting for PTY event")
}

fn output_bytes(deliveries: &[PtyDelivery]) -> Vec<u8> {
    deliveries
        .iter()
        .filter_map(|delivery| match delivery {
            PtyDelivery::Output(bytes) => Some(bytes.as_slice()),
            PtyDelivery::Event(_) => None,
        })
        .flatten()
        .copied()
        .collect()
}

fn count_bytes(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}
// Match an external config edit: commit atomically, then wait for the watcher
// to invalidate the router's settings cache before the next assertion.
async fn write_remotes(host: &Host, remotes: serde_json::Value) -> anyhow::Result<()> {
    host.watch_settings_paths(None);
    let generation = host.settings_generation();
    let staged = tempfile::NamedTempFile::new_in(&host.dirs.config)?;
    serde_json::to_writer(staged.as_file(), &json!({ "remotes": remotes }))?;
    staged.persist(host.dirs.settings_path())?;
    timeout(Duration::from_secs(5), async {
        while host.settings_generation() == generation {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}

async fn probe_remote_file_watch(
    events: &mut mpsc::UnboundedReceiver<DesktopEvent>,
    repository: &Path,
    remote_folder: &str,
    dir: &str,
) -> anyhow::Result<()> {
    let probe = repository.join(dir).join("watch-probe.txt");
    // Watch registration and the daemon's event subscription run on separate
    // streams. Keep generating changes until both paths are ready.
    timeout(Duration::from_secs(5), async {
        let mut retry = tokio::time::interval(Duration::from_millis(400));
        loop {
            tokio::select! {
                _ = retry.tick() => fs::write(&probe, "changed\n")?,
                event = events.recv() => {
                    if let DesktopEvent::Host(HostEvent::FilesChanged(event)) =
                        event.expect("host event channel closed")
                    {
                        if event.folder_path == remote_folder && event.dirs.iter().any(|d| d == dir) {
                            return Ok(());
                        }
                    }
                }
            }
        }
    })
    .await
    .with_context(|| format!("timed out waiting for remote file watch on {}", probe.display()))?
}

#[test]
fn desktop_remote_router_loopback() -> anyhow::Result<()> {
    let Some(_) = common::isolated_home("remote_router::desktop_remote_router_loopback") else {
        return Ok(());
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(desktop_remote_router_loopback_inner())
}

async fn desktop_remote_router_loopback_inner() -> anyhow::Result<()> {
    let temporary = tempdir()?;

    let repository = temporary.path().join("repository");
    common::init_repo(&repository)?;
    fs::create_dir(repository.join("src"))?;
    fs::write(repository.join("src/lib.rs"), "pub fn sentinel() {}\n")?;
    let repository_settings = repository.join(".axome");
    fs::create_dir(&repository_settings)?;
    fs::write(
        repository_settings.join("settings.jsonc"),
        r#"{"shell":{"binaryPathOverride":"sh","extraArgs":[]}}"#,
    )?;

    let (server, desktop_identity, remote_settings) = common::start_loop(temporary.path()).await?;
    let server_address = server.local_addr;
    let server_fingerprint = server.fingerprint;
    let settings_path = axome_core::HostDirs::under(temporary.path()).settings_path();

    let (host_events_send, mut host_events_receive) = mpsc::unbounded_channel();
    let host_events: EventSink<DesktopEvent> = Arc::new(move |event| {
        host_events_send
            .send(event)
            .map_err(|error| error.to_string())
    });
    let desktop = Arc::clone(&host_events);
    let host = Arc::new(Host::new(
        axome_core::HostOptions::new(axome_core::HostDirs::under(temporary.path()), "test.db"),
        Arc::new(move |event| desktop(DesktopEvent::Host(event))),
    )?);
    let router = WorkspaceRouter::with_events(Arc::clone(&host), host_events);

    // Pairing has its own daemon: this desktop is already authorized on `loop`.
    let pairing_config = temporary.path().join("pairing-config");
    let pairing_server = serve(ServeOptions {
        dirs: axome_core::HostDirs {
            config: pairing_config.clone(),
            data: temporary.path().join("pairing-data"),
            cache: temporary.path().join("pairing-cache"),
        },
        listen: Some("127.0.0.1:0".parse()?),
        config_file: None,
        web_assets_dir: None,
        bun: None,
    })
    .await?;
    let token = axome_server::auth::write_pairing_token(&pairing_config)?;
    let pair_link = format!(
        "axome-pair://{}/{}/{}",
        pairing_server.local_addr, pairing_server.fingerprint, token
    );
    let before_pair = fs::read(&settings_path)?;
    let wrong_link = format!(
        "axome-pair://{}/{}/wrong-token",
        pairing_server.local_addr, pairing_server.fingerprint
    );
    assert!(router
        .pair_remote(&wrong_link, "paired", false)
        .await
        .is_err());
    assert_eq!(fs::read(&settings_path)?, before_pair);
    let paired = router.pair_remote(&pair_link, "paired", false).await?;
    assert_eq!(paired.fingerprint, pairing_server.fingerprint.to_string());
    let after_pair = fs::read(&settings_path)?;
    assert!(router
        .pair_remote(&pair_link, "paired", false)
        .await
        .is_err());
    assert_eq!(fs::read(&settings_path)?, after_pair);
    let wrong_pin = format!(
        "axome-pair://{}/SHA256:{}/{}",
        pairing_server.local_addr,
        "00".repeat(32),
        token
    );
    assert!(router
        .pair_remote(&wrong_pin, "paired", true)
        .await
        .is_err());
    assert_eq!(fs::read(&settings_path)?, after_pair);
    let paired_repository = Target::remote_uri("paired", &repository.to_string_lossy());
    router
        .file_read(paired_repository, "hello.txt".into())
        .await?;
    assert!(router.remote_status("paired").await?.connected);
    pairing_server.shutdown().await;
    timeout(Duration::from_secs(10), async {
        loop {
            if let DesktopEvent::RemoteStatus {
                server,
                connected: false,
                last_error: Some(_),
                ..
            } = host_events_receive
                .recv()
                .await
                .expect("host event channel closed")
            {
                if server == "paired" {
                    break;
                }
            }
        }
    })
    .await
    .context("paired remote did not publish a disconnect error")?;
    let remote_repository = format!("axome://loop{}", repository.display());
    let canonical_repository = fs::canonicalize(&repository)?;
    let canonical_uri = Target::remote_uri("loop", &canonical_repository.to_string_lossy());

    let (started, mut closing_output) = terminal_view(
        &router,
        "window-close-run",
        &remote_repository,
        "closing-window",
        true,
    )
    .await;
    let close_token = started?;
    echo(
        &router,
        "window-close-run",
        ("closing-window", close_token),
        &mut closing_output,
        "__BEFORE_WINDOW_CLOSE__",
    )
    .await;
    let (started, _foreign_deliveries) = terminal_view(
        &router,
        "foreign-window-run",
        &remote_repository,
        "foreign-window",
        true,
    )
    .await;
    started?;
    router.release_window("closing-window");
    assert!(
        host.pty.run_state("window-close-run").is_none(),
        "closing a window must detach its proxy"
    );
    router.release_window("closing-window");
    assert!(
        host.pty.run_state("foreign-window-run").is_some(),
        "closing a window must leave another window's proxy attached"
    );
    router
        .shell_stop("foreign-window-run".into(), remote_repository.clone())
        .await?;
    assert!(
        router
            .active_work_list(Some("loop"))
            .await?
            .expect("loop remains connected")
            .terminals
            .iter()
            .any(|term| term.run_id == "window-close-run"),
        "daemon run must remain alive after releasing its desktop proxy"
    );
    let (reattached, mut reattached_output) = terminal_view(
        &router,
        "window-close-run",
        &remote_repository,
        "new-window",
        false,
    )
    .await;
    reattached?;
    assert_replay_marker(&mut reattached_output, b"__BEFORE_WINDOW_CLOSE__\r\n", true).await;
    router
        .shell_stop("window-close-run".into(), remote_repository.clone())
        .await?;

    assert_eq!(
        router
            .file_read(remote_repository.clone(), "hello.txt".into())
            .await?
            .content,
        "sentinel\n"
    );
    {
        use sha2::{Digest, Sha256};
        let body = vec![b'x'; 20 * 1024 * 1024];
        fs::write(repository.join("large.txt"), &body)?;
        let expected_hash = axome_core::encode_hex(&Sha256::digest(&body));
        for (index, folder) in [
            remote_repository.clone(),
            repository.to_string_lossy().into_owned(),
        ]
        .into_iter()
        .enumerate()
        {
            let stat = router.file_stat(folder.clone(), "large.txt".into()).await?;
            let streamed = router
                .read_file_stream(
                    "stream-test",
                    &format!("large-{index}"),
                    folder.clone(),
                    "large.txt".into(),
                    stat.version,
                    stat.size,
                    |_, _| {},
                )
                .await?;
            assert_eq!(streamed.content.as_bytes(), body);
            assert_eq!(streamed.version, expected_hash);
            let stat = router.file_stat(folder.clone(), "large.txt".into()).await?;
            let chunks = std::sync::atomic::AtomicUsize::new(0);
            let interrupted = router
                .read_file_stream(
                    "stream-test",
                    "in-flight",
                    folder,
                    "large.txt".into(),
                    stat.version,
                    stat.size,
                    |bytes, total| {
                        if bytes > 0 {
                            assert!(bytes < total, "cancel while the file is still being read");
                            assert_eq!(
                                chunks.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                                0,
                                "no further chunks should be delivered after cancellation"
                            );
                            router.cancel_file_read("stream-test", "in-flight");
                        }
                    },
                )
                .await;
            assert!(interrupted.is_err());
            assert_eq!(chunks.load(std::sync::atomic::Ordering::Relaxed), 1);
        }
        let huge = fs::File::create(repository.join("huge.txt"))?;
        huge.set_len(300 * 1024 * 1024)?;
        let stat = router
            .file_stat(remote_repository.clone(), "huge.txt".into())
            .await?;
        assert!(router
            .read_file_stream(
                "stream-test",
                "huge",
                remote_repository.clone(),
                "huge.txt".into(),
                stat.version,
                stat.size,
                |_, _| {}
            )
            .await
            .is_err());
        router.cancel_file_read("stream-test", "cancel-first");
        let stat = router
            .file_stat(remote_repository.clone(), "large.txt".into())
            .await?;
        assert!(router
            .read_file_stream(
                "stream-test",
                "cancel-first",
                remote_repository.clone(),
                "large.txt".into(),
                stat.version.clone(),
                stat.size,
                |_, _| {}
            )
            .await
            .is_err());
        let other_owner = router
            .read_file_stream(
                "other-window",
                "cancel-first",
                remote_repository.clone(),
                "large.txt".into(),
                stat.version,
                stat.size,
                |_, _| {},
            )
            .await?;
        assert_eq!(other_owner.version, expected_hash);
        router.release_window("stream-test");
        fs::remove_file(repository.join("large.txt"))?;
        fs::remove_file(repository.join("huge.txt"))?;
    }
    assert!(router
        .files_read_dir(remote_repository.clone(), String::new(), false)
        .await?
        .iter()
        .any(|entry| entry.name == "hello.txt"));
    assert!(
        router
            .git_get_summary(remote_repository.clone())
            .await?
            .is_repo
    );
    assert_eq!(
        router.folder_resolve(remote_repository.clone()).await?.path,
        canonical_uri
    );
    // Browsing a remote folder must hand back remote URIs, or the folder
    // switcher walks out of the workspace on the first click.
    let listed = router
        .folder_list_entries(remote_repository.clone(), false)
        .await?;
    let source = listed
        .iter()
        .find(|entry| entry.name == "src")
        .expect("remote listing includes src");
    assert!(source.is_dir);
    assert_eq!(source.path, format!("{canonical_uri}/src"));
    assert_eq!(
        router
            .file_read(
                repository.to_string_lossy().into_owned(),
                "hello.txt".into(),
            )
            .await?
            .content,
        "sentinel\n"
    );

    router
        .files_watch_dirs(
            "desktop-window".into(),
            remote_repository.clone(),
            vec![String::new()],
        )
        .await?;
    probe_remote_file_watch(&mut host_events_receive, &repository, &canonical_uri, "").await?;

    write_remotes(
        &host,
        json!({
            "loop": {
                "address": "not-a-socket",
                "fingerprint": server_fingerprint.to_string(),
            }
        }),
    )
    .await?;
    let changed_address = router
        .file_read(remote_repository.clone(), "hello.txt".into())
        .await
        .expect_err("settings generation change must invalidate cached address");
    assert!(changed_address.to_string().contains("cannot resolve"));

    write_remotes(
        &host,
        json!({
            "loop": {
                "address": server_address.to_string(),
                "fingerprint": "bad",
            }
        }),
    )
    .await?;
    assert!(matches!(
        router
            .file_read(remote_repository.clone(), "hello.txt".into())
            .await
            .expect_err("settings generation change must invalidate cached pin"),
        ApiError::InvalidArgument(_)
    ));

    write_remotes(&host, json!({})).await?;
    assert!(router
        .file_read(remote_repository.clone(), "hello.txt".into())
        .await
        .expect_err("removed remote must prune cached client")
        .to_string()
        .contains("Unknown remote server"));

    write_remotes(&host, remote_settings.clone()).await?;
    assert_eq!(
        router
            .file_read(remote_repository.clone(), "hello.txt".into())
            .await?
            .content,
        "sentinel\n"
    );

    // A settings-only remote (as Home Manager writes it) against a daemon with a
    // provisioned identity: the desktop is rejected until the server declares its
    // fingerprint, then admitted with no pairing, as with SSH authorized_keys.
    let server_key = temporary.path().join("declared-server.pem");
    let server_fingerprint = Identity::create(&server_key)?.fingerprint();
    let declared_keys = temporary.path().join("declared-keys");
    fs::write(&declared_keys, "")?;
    let declared_config = temporary.path().join("declared-config");
    fs::create_dir_all(&declared_config)?;
    fs::write(
        declared_config.join("server.jsonc"),
        json!({ "identityFile": server_key, "authorizedKeysFile": declared_keys }).to_string(),
    )?;
    let declared_server = serve(ServeOptions {
        dirs: axome_core::HostDirs {
            config: declared_config.clone(),
            data: temporary.path().join("declared-data"),
            cache: temporary.path().join("declared-cache"),
        },
        listen: Some("127.0.0.1:0".parse()?),
        config_file: None,
        web_assets_dir: None,
        bun: None,
    })
    .await?;
    let mut remotes = remote_settings.clone();
    remotes["declared"] = json!({
        "address": declared_server.local_addr.to_string(),
        "fingerprint": server_fingerprint.to_string(),
    });
    write_remotes(&host, remotes).await?;
    let declared_repository = Target::remote_uri("declared", &repository.to_string_lossy());
    // Rejection may be an RPC error or the daemon closing QUIC; test access, not wording.
    router
        .file_read(declared_repository.clone(), "hello.txt".into())
        .await
        .expect_err("undeclared desktop must be rejected");
    fs::write(
        &declared_keys,
        format!("{} desktop\n", desktop_identity.fingerprint()),
    )?;
    assert_eq!(
        router
            .file_read(declared_repository, "hello.txt".into())
            .await?
            .content,
        "sentinel\n"
    );
    assert!(!declared_config.join("authorized_keys").exists());
    declared_server.shutdown().await;
    write_remotes(&host, remote_settings.clone()).await?;
    router
        .files_watch_dirs(
            "desktop-window".into(),
            remote_repository.clone(),
            vec!["src".into()],
        )
        .await?;
    assert!(matches!(
        Target::parse("axome://"),
        Err(ApiError::InvalidArgument(_))
    ));

    let (started, mut deliveries) = terminal_view(
        &router,
        "reconnect-run",
        &remote_repository,
        "desktop-window",
        true,
    )
    .await;
    let token = started?;
    let before_loss = echo(
        &router,
        "reconnect-run",
        ("desktop-window", token),
        &mut deliveries,
        "__READY_REMOTE__",
    )
    .await;
    assert!(router.close_remote_for_test("loop").await);
    router
        .file_read(remote_repository.clone(), "hello.txt".into())
        .await?;
    let reconnect_replay = receive_through(&mut deliveries, |event| {
        matches!(event, PtyEvent::Synced { .. })
    })
    .await;
    let after_loss = echo(
        &router,
        "reconnect-run",
        ("desktop-window", token),
        &mut deliveries,
        "__AFTER_REMOTE__",
    )
    .await;
    let all_output = [
        output_bytes(&before_loss),
        output_bytes(&reconnect_replay),
        output_bytes(&after_loss),
    ]
    .concat();
    assert_eq!(count_bytes(&all_output, b"__READY_REMOTE__\r\n"), 1);
    assert_eq!(count_bytes(&all_output, b"__AFTER_REMOTE__\r\n"), 1);
    assert!(!reconnect_replay
        .iter()
        .chain(&after_loss)
        .any(|delivery| matches!(
            delivery,
            PtyDelivery::Event(PtyEvent::Error { message, .. })
                if message.contains("lost while disconnected")
        )));
    // Use a different directory so a queued event from the first watch cannot
    // be mistaken for a notification from the restored watch.
    probe_remote_file_watch(&mut host_events_receive, &repository, &canonical_uri, "src").await?;
    let original_pid = before_loss
        .iter()
        .find_map(|delivery| match delivery {
            PtyDelivery::Event(PtyEvent::Started { pid, .. }) => *pid,
            _ => None,
        })
        .expect("original remote process started");
    let (second_owner, mut second_deliveries) = terminal_view(
        &router,
        "reconnect-run",
        &remote_repository,
        "foreign-window",
        false,
    )
    .await;
    second_owner?;
    assert!(router.run_status("reconnect-run".into()).await?.live);
    echo(
        &router,
        "reconnect-run",
        ("desktop-window", token),
        &mut deliveries,
        "__OWNER_STILL_LIVE__",
    )
    .await;
    receive_output_until(&mut second_deliveries, b"__OWNER_STILL_LIVE__\r\n").await;
    router.release_window("foreign-window");
    echo(
        &router,
        "reconnect-run",
        ("desktop-window", token),
        &mut deliveries,
        "__AFTER_OTHER_WINDOW_CLOSE__",
    )
    .await;

    let (reloaded, mut reloaded_deliveries) = terminal_view(
        &router,
        "reconnect-run",
        &remote_repository,
        "desktop-window",
        false,
    )
    .await;
    let reload_token = reloaded?;
    assert!(router
        .run_write(
            "reconnect-run".into(),
            "desktop-window".into(),
            token,
            b"stale input".to_vec()
        )
        .await
        .is_err());
    assert!(router
        .run_resize(
            "reconnect-run".into(),
            "desktop-window".into(),
            token,
            80,
            24
        )
        .await
        .is_err());
    router
        .pty_detach_view("reconnect-run".into(), "desktop-window".into(), token)
        .await?;
    let replay = receive_through(&mut reloaded_deliveries, |event| {
        matches!(event, PtyEvent::Synced { .. })
    })
    .await;
    let replay_bytes = output_bytes(&replay);
    for marker in [
        b"__READY_REMOTE__\r\n".as_slice(),
        b"__AFTER_REMOTE__\r\n",
        b"__OWNER_STILL_LIVE__\r\n",
        b"__AFTER_OTHER_WINDOW_CLOSE__\r\n",
    ] {
        assert_eq!(
            count_bytes(&replay_bytes, marker),
            1,
            "reload replay lost or duplicated output"
        );
    }
    let replay_pid = replay
        .iter()
        .find_map(|delivery| match delivery {
            PtyDelivery::Event(PtyEvent::Started { pid, .. }) => *pid,
            _ => None,
        })
        .expect("replay includes original process start");
    assert_eq!(replay_pid, original_pid);
    echo(
        &router,
        "reconnect-run",
        ("desktop-window", reload_token),
        &mut reloaded_deliveries,
        "__AFTER_RELOAD__",
    )
    .await;
    router
        .shell_stop("reconnect-run".into(), remote_repository.clone())
        .await?;

    let (started, mut last_owner_deliveries) = terminal_view(
        &router,
        "last-owner-run",
        &remote_repository,
        "last-window",
        true,
    )
    .await;
    let last_token = started?;
    echo(
        &router,
        "last-owner-run",
        ("last-window", last_token),
        &mut last_owner_deliveries,
        "__BEFORE_OWNER_DETACH__",
    )
    .await;
    assert!(router.run_status("last-owner-run".into()).await?.live);
    router
        .pty_detach_view("last-owner-run".into(), "last-window".into(), last_token)
        .await?;
    assert!(router.server_for_run("last-owner-run").is_none());
    assert!(
        router
            .active_work_list(Some("loop"))
            .await?
            .expect("loop remains connected")
            .terminals
            .iter()
            .any(|term| term.run_id == "last-owner-run"),
        "last-owner detach must leave daemon run live"
    );

    let (resumed, mut resumed_owner_deliveries) = terminal_view(
        &router,
        "last-owner-run",
        &remote_repository,
        "replacement-window",
        false,
    )
    .await;
    let resumed_owner_token = resumed?;
    assert_replay_marker(
        &mut resumed_owner_deliveries,
        b"__BEFORE_OWNER_DETACH__\r\n",
        true,
    )
    .await;
    assert!(router.run_status("last-owner-run".into()).await?.live);
    echo(
        &router,
        "last-owner-run",
        ("replacement-window", resumed_owner_token),
        &mut resumed_owner_deliveries,
        "__AFTER_OWNER_DETACH__",
    )
    .await;
    router
        .shell_stop("last-owner-run".into(), remote_repository.clone())
        .await?;

    let (started, mut detached_deliveries) = terminal_view(
        &router,
        "detached-run",
        &remote_repository,
        "replacement-window",
        true,
    )
    .await;
    let detached_token = started?;
    echo(
        &router,
        "detached-run",
        ("replacement-window", detached_token),
        &mut detached_deliveries,
        "__BEFORE_DETACH__",
    )
    .await;
    assert_eq!(
        host.shutdown().0,
        0,
        "remote shutdown must detach, not kill"
    );
    drop(router);
    drop(host);

    let host = Arc::new(Host::new(
        axome_core::HostOptions::new(
            axome_core::HostDirs::under(temporary.path()),
            "axome-restarted.db",
        ),
        Arc::new(|_| Ok(())),
    )?);
    let router = WorkspaceRouter::new(Arc::clone(&host));
    let (resumed, mut resumed_deliveries) = terminal_view(
        &router,
        "detached-run",
        &remote_repository,
        "restarted-window",
        false,
    )
    .await;
    let resumed_token = resumed?;
    assert_replay_marker(&mut resumed_deliveries, b"__BEFORE_DETACH__\r\n", true).await;
    echo(
        &router,
        "detached-run",
        ("restarted-window", resumed_token),
        &mut resumed_deliveries,
        "__AFTER_DETACH__",
    )
    .await;
    router
        .shell_stop("detached-run".into(), remote_repository.clone())
        .await?;

    let (started, mut completed_deliveries) = terminal_view(
        &router,
        "completed-run",
        &remote_repository,
        "restarted-window",
        true,
    )
    .await;
    let completed_token = started?;
    router
        .run_write(
            "completed-run".into(),
            "restarted-window".into(),
            completed_token,
            b"printf '\\036COMPLETED_TAIL\\037'; exit 7\n".to_vec(),
        )
        .await?;
    let completed = receive_through(&mut completed_deliveries, |event| {
        matches!(event, PtyEvent::Exit { .. })
    })
    .await;
    assert!(output_bytes(&completed)
        .windows(b"\x1eCOMPLETED_TAIL\x1f".len())
        .any(|window| window == b"\x1eCOMPLETED_TAIL\x1f"));
    drop(router);
    drop(host);

    let host = Arc::new(Host::new(
        axome_core::HostOptions::new(
            axome_core::HostDirs::under(temporary.path()),
            "axome-replayed.db",
        ),
        Arc::new(|_| Ok(())),
    )?);
    let router = WorkspaceRouter::new(Arc::clone(&host));
    let (replayed, mut replayed_deliveries) = terminal_view(
        &router,
        "completed-run",
        &remote_repository,
        "replayed-window",
        false,
    )
    .await;
    replayed?;
    let replayed = receive_through(&mut replayed_deliveries, |event| {
        matches!(event, PtyEvent::Exit { .. })
    })
    .await;
    assert!(output_bytes(&replayed)
        .windows(b"\x1eCOMPLETED_TAIL\x1f".len())
        .any(|window| window == b"\x1eCOMPLETED_TAIL\x1f"));
    assert!(replayed.iter().any(|delivery| matches!(
        delivery,
        PtyDelivery::Event(PtyEvent::Exit { code: Some(7), .. })
    )));
    router
        .shell_stop("completed-run".into(), remote_repository.clone())
        .await?;

    let (started, mut orphan_deliveries) = terminal_view(
        &router,
        "orphan-run",
        &remote_repository,
        "replayed-window",
        true,
    )
    .await;
    let orphan_token = started?;
    echo(
        &router,
        "orphan-run",
        ("replayed-window", orphan_token),
        &mut orphan_deliveries,
        "__BEFORE_ORPHAN__",
    )
    .await;
    write_remotes(
        &host,
        json!({
            "loop": {
                "address": "axome-unreachable.invalid:7420",
                "fingerprint": server_fingerprint.to_string(),
            }
        }),
    )
    .await?;
    assert!(
        router
            .shell_stop("orphan-run".into(), remote_repository.clone())
            .await
            .is_err(),
        "an unreachable daemon must fail the stop"
    );
    assert_eq!(router.pending_stops_for_test().len(), 1);
    drop(router);
    drop(host);
    let host = Arc::new(Host::new(
        axome_core::HostOptions::new(
            axome_core::HostDirs::under(temporary.path()),
            "axome-replayed.db",
        ),
        Arc::new(|_| Ok(())),
    )?);
    let router = WorkspaceRouter::new(Arc::clone(&host));
    assert_eq!(
        router.pending_stops_for_test().len(),
        1,
        "a pending stop must survive a desktop restart"
    );
    router.retry_pending_stops();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        router.pending_stops_for_test().len(),
        1,
        "retry must keep pending stop while daemon is unreachable"
    );
    write_remotes(&host, remote_settings.clone()).await?;
    router.retry_pending_stops();
    timeout(Duration::from_secs(60), async {
        while !router.pending_stops_for_test().is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("timed out waiting for the pending remote stop to land");
    let (missing, _) = terminal_view(
        &router,
        "orphan-run",
        &remote_repository,
        "replayed-window",
        false,
    )
    .await;
    assert!(
        matches!(missing, Err(ApiError::NotFound(_))),
        "retry must actually stop the daemon run: {missing:?}"
    );
    let (orphan_restart, mut orphan_restart_deliveries) = terminal_view(
        &router,
        "orphan-run",
        &remote_repository,
        "replayed-window",
        true,
    )
    .await;
    let restart_token = orphan_restart?;
    assert_replay_marker(
        &mut orphan_restart_deliveries,
        b"__BEFORE_ORPHAN__\r\n",
        false,
    )
    .await;
    echo(
        &router,
        "orphan-run",
        ("replayed-window", restart_token),
        &mut orphan_restart_deliveries,
        "__AFTER_ORPHAN_RESTART__",
    )
    .await;
    router
        .shell_stop("orphan-run".into(), remote_repository.clone())
        .await?;

    server.shutdown().await;
    Ok(())
}
