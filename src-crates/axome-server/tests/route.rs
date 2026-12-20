use crate::support::{init_repo, machines_changed, open_events, serve_dirs, Daemon};
use anyhow::{bail, Result};
use axome_client::{
    transport::IDLE_TIMEOUT,
    wire::{read_frame, read_tagged_frame, write_raw_frame, Frame},
    Client, ClientError,
};
use axome_protocol::{
    machines::{MachineState, MachineStatus},
    pty::{PtyEvent, PtyKind, TerminalAction},
    rpc::{EventFrame, HostEventWire, Open, PtyDown, Reply, Request, Response, WireError},
};
use axome_server::serve;
use std::{fs, path::Path, sync::mpsc, time::Duration};
use tokio::{sync::oneshot, time::timeout};

const WAIT: Duration = Duration::from_secs(15);

async fn paired_hub() -> Result<(Daemon, Daemon, Client, String)> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let client = a.local_client().await?;
    let id = client
        .machine_pair(b.pair_link(false).await?, "B".into(), false)
        .await?
        .id;
    Ok((a, b, client, id))
}

#[tokio::test(flavor = "multi_thread")]
async fn only_local_clients_route_and_remote_events_follow_remote_claims() -> Result<()> {
    let (a, b, client, id) = paired_hub().await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let folder_path = repo.path().to_string_lossy().into_owned();
    let request = Request::FileStat {
        folder_path: folder_path.clone(),
        file_path: "hello.txt".into(),
    };
    let paired = a.paired_client().await?;
    assert!(matches!(paired.call(Some(&id), &request).await,
        Err(ClientError::Wire(WireError::Unauthorized {message})) if message == "this client cannot reach other machines"));
    paired.close();
    let (_send, mut rejected) = client.open_stream(Some(&id), Open::Events).await?;
    assert!(matches!(
        read_frame::<Response>(&mut rejected).await?,
        Err(WireError::InvalidArgument { .. })
    ));
    let mut events = open_events(&client).await?;
    let stat = client
        .call_as(Some(&id), &request, Reply::file_stat)
        .await?;
    assert_eq!(stat.size, b"sentinel\n".len() as u64);
    client
        .call(
            Some(&id),
            &Request::FilesWatchDirs {
                folder_path: folder_path.clone(),
                dirs: vec![String::new()],
            },
        )
        .await?;
    fs::write(repo.path().join("created"), "new")?;
    timeout(WAIT, async {
        loop {
            if let EventFrame::Host {
                host,
                event: HostEventWire::FilesChanged(event),
            } = read_frame(&mut events).await?
            {
                assert_eq!(host.as_ref(), Some(&id));
                assert_eq!(event.folder_path, folder_path);
                return Ok::<_, ClientError>(());
            }
        }
    })
    .await??;
    client.close();
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_echoes_through_the_hub() -> Result<()> {
    let (a, b, client, id) = paired_hub().await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let folder_path = repo.path().to_string_lossy().into_owned();
    let run_id = "route-shell".to_owned();
    client
        .call(
            Some(&id),
            &Request::ShellStart {
                run_id: run_id.clone(),
                folder_path: folder_path.clone(),
                preset: None,
                cols: 80,
                rows: 24,
            },
        )
        .await?;
    let (mut send, mut recv) = client
        .open_stream(
            Some(&id),
            Open::Pty {
                run_id,
                folder_path,
                terminal: PtyKind::Shell { preset: None },
                cursor: Default::default(),
            },
        )
        .await?;
    timeout(WAIT, async {
        let mut output = Vec::new();
        loop {
            match read_tagged_frame::<PtyDown>(&mut recv).await? {
                Frame::Raw(bytes) => {
                    output.extend_from_slice(&bytes[8..]);
                    if String::from_utf8_lossy(&output).contains("remote-echo") {
                        return Ok(());
                    }
                }
                Frame::Json(PtyDown::Event {
                    event: PtyEvent::Synced { .. },
                    ..
                }) => {
                    write_raw_frame(&mut send, b"printf '%s%s' 'remote-' 'echo'; exit\n").await?;
                }
                Frame::Json(PtyDown::Closed { error }) => bail!("{error:?}"),
                Frame::Json(_) => {}
            }
        }
    })
    .await??;
    client.close();
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

async fn expect_status(
    events: &mut axome_client::transport::RecvStream,
    id: &str,
    expected: MachineState,
) -> Result<MachineStatus> {
    timeout(WAIT, async {
        loop {
            if let EventFrame::HostStatus { host, status } = read_frame(events).await? {
                assert_eq!(host, id);
                assert_eq!(status.state, expected);
                assert_eq!(
                    status.last_error.is_some(),
                    expected == MachineState::Unreachable
                );
                return Ok(status);
            }
        }
    })
    .await?
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_event_open_never_reports_connected() -> Result<()> {
    let (a, b, client, id) = paired_hub().await?;
    b.local_client()
        .await?
        .device_remove(a.handle.id.to_string())
        .await?;
    let mut events = open_events(&client).await?;
    assert!(matches!(
        client.call(Some(&id), &Request::FolderHome {}).await,
        Err(ClientError::Wire(WireError::HostUnavailable { .. }))
    ));
    expect_status(&mut events, &id, MachineState::Unreachable).await?;
    // Restoring access must wake the existing route without another routed call.
    client
        .machine_pair(b.pair_link(false).await?, "B".into(), true)
        .await?;
    expect_status(&mut events, &id, MachineState::Connected).await?;
    client.machine_remove(id).await?;
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn hand_removal_ends_both_windows_routes_and_readding_dials_again() -> Result<()> {
    let (a, b, first, id) = paired_hub().await?;
    let second = a.local_client().await?;
    let mut first_events = open_events(&first).await?;
    let mut second_events = open_events(&second).await?;
    let request = Request::FolderHome {};
    let mut windows = [(&first, &mut first_events), (&second, &mut second_events)];
    for (client, events) in &mut windows {
        client.call(Some(&id), &request).await?;
        expect_status(events, &id, MachineState::Connected).await?;
    }
    // Let the inventory turn over before either window processes the removal.
    let observer = a.local_client().await?;
    let mut changes = open_events(&observer).await?;
    let path = a.config.path().join("settings.jsonc");
    let saved = fs::read(&path)?;
    fs::write(&path, "{}")?;
    machines_changed(&mut changes).await?;
    fs::write(path, saved)?;
    machines_changed(&mut changes).await?;
    for (client, events) in windows {
        client.call(Some(&id), &request).await?;
        let removed = expect_status(events, &id, MachineState::Idle).await?;
        assert_eq!(removed.route, None);
        expect_status(events, &id, MachineState::Connected).await?;
    }
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn loss_fails_requests_and_reconnects_without_another_open() -> Result<()> {
    let (a, b, client, id) = paired_hub().await?;
    let mut events = open_events(&client).await?;
    let request = Request::FolderHome {};
    client.call(Some(&id), &request).await?;
    expect_status(&mut events, &id, MachineState::Connected).await?;
    let mut options = serve_dirs(b.config.path(), b.data.path());
    let b_address = b.handle.network_addr.unwrap().to_string();
    options.listen = b.handle.network_addr;
    b.handle.shutdown().await;
    expect_status(&mut events, &id, MachineState::Unreachable).await?;
    // Make a retry fail immediately rather than waiting for the QUIC handshake timeout.
    let path = a.config.path().join("settings.jsonc");
    let saved = fs::read_to_string(&path)?;
    fs::write(&path, saved.replace(&b_address, "missing-port"))?;
    machines_changed(&mut events).await?;
    assert!(matches!(
        client.call(Some(&id), &request).await,
        Err(ClientError::Wire(WireError::HostUnavailable {host, ..})) if host == id
    ));
    expect_status(&mut events, &id, MachineState::Unreachable).await?;
    fs::write(path, saved)?;
    let restarted = serve(options).await?;
    expect_status(&mut events, &id, MachineState::Connected).await?;
    client.call(Some(&id), &request).await?;
    client.close();
    a.handle.shutdown().await;
    restarted.shutdown().await;
    Ok(())
}

/// A daemon on its own single-threaded runtime. Sending on the returned channel
/// stops polling that runtime without dropping it: the machine then answers
/// nothing, not even keep-alives, like one that lost power. The sent oneshot
/// fires once the runtime is no longer driven.
fn freezable_daemon() -> Result<(Daemon, mpsc::Sender<oneshot::Sender<()>>)> {
    let (started, daemon) = mpsc::channel();
    let (freeze, frozen) = mpsc::channel::<oneshot::Sender<()>>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let acknowledge = runtime.block_on(async {
            let _ = started.send(Daemon::start(None).await);
            // Keep serving until told to freeze.
            tokio::task::spawn_blocking(move || frozen.recv()).await
        });
        // `block_on` returned, so nothing polls B's tasks from here on.
        if let Ok(Ok(acknowledge)) = acknowledge {
            let _ = acknowledge.send(());
        }
        // Holding the runtime keeps every socket open but unread.
        loop {
            std::thread::park();
        }
    });
    Ok((daemon.recv()??, freeze))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_peer_fails_a_routed_call_within_the_idle_timeout() -> Result<()> {
    let a = Daemon::start(None).await?;
    let (b, freeze) = freezable_daemon()?;
    let client = a.local_client().await?;
    let id = client
        .machine_pair(b.pair_link(false).await?, "B".into(), false)
        .await?
        .id;
    let request = Request::FolderHome {};
    client.call(Some(&id), &request).await?;
    let (frozen, is_frozen) = oneshot::channel();
    freeze.send(frozen)?;
    is_frozen.await?;
    let started = std::time::Instant::now();
    let result = timeout(IDLE_TIMEOUT + WAIT, client.call(Some(&id), &request)).await?;
    assert!(
        matches!(&result, Err(ClientError::Wire(WireError::HostUnavailable { host, .. })) if *host == id),
        "{result:?}"
    );
    assert!(started.elapsed() >= IDLE_TIMEOUT - Duration::from_secs(5));
    client.close();
    a.handle.shutdown().await;
    // B stays frozen; dropping it only removes its temp dirs, its thread goes with the process.
    drop(b);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_parked_on_a_frozen_peer_leave_local_execution_free() -> Result<()> {
    let a = Daemon::start(None).await?;
    let (b, freeze) = freezable_daemon()?;
    let client = a.local_client().await?;
    let id = client
        .machine_pair(b.pair_link(false).await?, "B".into(), false)
        .await?
        .id;
    let request = Request::FolderHome {};
    client.call(Some(&id), &request).await?;
    let (frozen, is_frozen) = oneshot::channel();
    freeze.send(frozen)?;
    is_frozen.await?;
    // As many calls as there are execution permits, each waiting out B's idle timeout.
    let parked = futures_util::future::join_all((0..64).map(|_| client.call(Some(&id), &request)));
    let local = async {
        // Let the parked calls reach A first.
        tokio::time::sleep(Duration::from_secs(1)).await;
        client.call(None, &request).await
    };
    tokio::select! {
        _ = parked => bail!("routed calls ended before the frozen peer timed out"),
        local = timeout(WAIT, local) => { local??; }
    }
    client.close();
    a.handle.shutdown().await;
    drop(b);
    Ok(())
}

async fn shell_start(
    client: &Client,
    host: Option<&str>,
    run_id: &str,
    folder: &str,
) -> Result<()> {
    client
        .call_as(
            host,
            &Request::ShellStart {
                run_id: run_id.into(),
                folder_path: folder.into(),
                preset: None,
                cols: 80,
                rows: 24,
            },
            Reply::shell_start,
        )
        .await?;
    Ok(())
}

async fn close_run(
    client: &Client,
    host: Option<&str>,
    run_id: &str,
    folder: &str,
    terminal: PtyKind,
) -> Result<(), ClientError> {
    client
        .call_as(
            host,
            &Request::TerminalAction {
                folder_path: folder.into(),
                run_id: run_id.into(),
                terminal,
                action: TerminalAction::Close,
            },
            Reply::terminal_action,
        )
        .await
}

async fn terminals(
    client: &Client,
    host: Option<&str>,
) -> Result<Vec<(String, String)>, ClientError> {
    let work = client
        .call_as(host, &Request::ActiveWorkList {}, Reply::active_work_list)
        .await?;
    Ok(work
        .terminals
        .into_iter()
        .map(|row| (row.run_id, row.folder_path))
        .collect())
}

fn repo() -> Result<(tempfile::TempDir, String)> {
    let dir = tempfile::tempdir()?;
    init_repo(dir.path())?;
    let folder = fs::canonicalize(dir.path())?.to_string_lossy().into_owned();
    Ok((dir, folder))
}

#[tokio::test(flavor = "multi_thread")]
async fn one_machines_active_work_failure_leaves_the_others_listing() -> Result<()> {
    let (a, b, client, b_id) = paired_hub().await?;
    let c = Daemon::start(None).await?;
    let c_id = client
        .machine_pair(c.pair_link(false).await?, "C".into(), false)
        .await?
        .id;
    let mut events = open_events(&client).await?;
    let (_local_repo, local) = repo()?;
    let (_remote_repo, remote) = repo()?;
    shell_start(&client, None, "local-shell", &local).await?;
    shell_start(&client, Some(&b_id), "remote-shell", &remote).await?;
    terminals(&client, Some(&c_id)).await?;
    // C goes away and its address stops answering, so the retry fails at once.
    let c_address = c.handle.network_addr.unwrap().to_string();
    c.handle.shutdown().await;
    timeout(WAIT, async {
        loop {
            if let EventFrame::HostStatus { host, status } = read_frame(&mut events).await? {
                if host == c_id && status.state == MachineState::Unreachable {
                    return Ok::<_, ClientError>(());
                }
            }
        }
    })
    .await??;
    let path = a.config.path().join("settings.jsonc");
    fs::write(
        &path,
        fs::read_to_string(&path)?.replace(&c_address, "missing-port"),
    )?;
    machines_changed(&mut events).await?;
    let failed = terminals(&client, Some(&c_id)).await;
    assert!(
        matches!(&failed, Err(ClientError::Wire(WireError::HostUnavailable { host, .. })) if *host == c_id),
        "{failed:?}"
    );
    assert_eq!(
        terminals(&client, None).await?,
        [("local-shell".into(), local.clone())]
    );
    assert_eq!(
        terminals(&client, Some(&b_id)).await?,
        [("remote-shell".into(), remote.clone())]
    );
    close_run(
        &client,
        None,
        "local-shell",
        &local,
        PtyKind::Shell { preset: None },
    )
    .await?;
    close_run(
        &client,
        Some(&b_id),
        "remote-shell",
        &remote,
        PtyKind::Shell { preset: None },
    )
    .await?;
    client.close();
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

async fn attach_shell(
    client: &Client,
    host: Option<&str>,
    run_id: &str,
    folder: &str,
) -> Result<(), ClientError> {
    let (_send, mut recv) = client
        .open_stream(
            host,
            Open::Pty {
                run_id: run_id.into(),
                folder_path: folder.into(),
                terminal: PtyKind::Shell { preset: None },
                cursor: Default::default(),
            },
        )
        .await?;
    loop {
        match read_tagged_frame::<PtyDown>(&mut recv).await? {
            Frame::Json(PtyDown::Event {
                event: PtyEvent::Synced { .. },
                ..
            }) => return Ok(()),
            Frame::Json(PtyDown::Closed { error }) => return Err(ClientError::Wire(error)),
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unattached_stop_reaches_only_the_named_machine() -> Result<()> {
    let (a, b, client, id) = paired_hub().await?;
    let (_local_repo, local) = repo()?;
    let (_remote_repo, remote) = repo()?;
    let (_wrong_repo, wrong) = repo()?;
    let run = "same-run-id";
    let shell = || PtyKind::Shell { preset: None };
    let remote_lists_run = || async {
        Ok::<_, ClientError>(
            terminals(&client, Some(&id))
                .await?
                .iter()
                .any(|(run_id, _)| run_id == run),
        )
    };
    // Closing a run the machine does not know is not an error.
    close_run(&client, Some(&id), run, &remote, shell()).await?;
    shell_start(&client, Some(&id), run, &remote).await?;
    shell_start(&client, None, run, &local).await?;
    for (folder, terminal) in [
        (&wrong, shell()),
        (
            &remote,
            PtyKind::Task {
                task_id: "wrong".into(),
            },
        ),
    ] {
        let refused = close_run(&client, Some(&id), run, folder, terminal).await;
        assert!(
            matches!(
                refused,
                Err(ClientError::Wire(WireError::InvalidArgument { .. }))
            ),
            "{refused:?}"
        );
        assert!(
            remote_lists_run().await?,
            "a mismatched stop left the run live"
        );
    }
    close_run(&client, Some(&id), run, &remote, shell()).await?;
    // Listing, not RunStatus: that would wait on the run's gate and hide an early reply.
    assert!(
        !remote_lists_run().await?,
        "the stop replied before the run was removed"
    );
    let local_status = client
        .call_as(
            None,
            &Request::RunStatus { run_id: run.into() },
            Reply::run_status,
        )
        .await?;
    assert!(
        local_status.live,
        "the stop reached this machine's run with the same id"
    );
    let reattach = attach_shell(&client, Some(&id), run, &remote).await;
    assert!(
        matches!(reattach, Err(ClientError::Wire(WireError::NotFound { .. }))),
        "{reattach:?}"
    );
    attach_shell(&client, None, run, &local).await?;
    close_run(&client, None, run, &local, shell()).await?;
    client.close();
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_on_another_machine_arrives_once_and_in_order() -> Result<()> {
    let (a, b, client, id) = paired_hub().await?;
    let (_repo, folder) = repo()?;
    let mut events = open_events(&client).await?;
    client
        .call(
            Some(&id),
            &Request::FileRename {
                folder_path: folder.clone(),
                old_path: "hello.txt".into(),
                new_path: "renamed.txt".into(),
            },
        )
        .await?;
    assert!(Path::new(&folder).join("renamed.txt").exists());
    client
        .call(
            Some(&id),
            &Request::FileDelete {
                folder_path: folder.clone(),
                file_path: "renamed.txt".into(),
                permanent: true,
            },
        )
        .await?;
    // FileDeleted follows FileMoved on the same stream: count every move, from
    // any machine, up to that marker.
    timeout(WAIT, async {
        let mut moved = 0;
        loop {
            match read_frame::<EventFrame>(&mut events).await? {
                EventFrame::Host {
                    host,
                    event:
                        HostEventWire::FileMoved {
                            folder_path,
                            old_path,
                            new_path,
                            replace_destination,
                        },
                } => {
                    assert_eq!(host.as_ref(), Some(&id));
                    assert_eq!(folder_path, folder);
                    assert_eq!(old_path, format!("{folder}/hello.txt"));
                    assert_eq!(new_path, format!("{folder}/renamed.txt"));
                    assert!(!replace_destination);
                    moved += 1;
                }
                EventFrame::Host {
                    host,
                    event: HostEventWire::FileDeleted(path),
                } => {
                    assert_eq!(host.as_ref(), Some(&id));
                    assert_eq!(path, format!("{folder}/renamed.txt"));
                    assert_eq!(moved, 1, "expected exactly one move");
                    return Ok::<_, ClientError>(());
                }
                _ => {}
            }
        }
    })
    .await??;
    client.close();
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}
