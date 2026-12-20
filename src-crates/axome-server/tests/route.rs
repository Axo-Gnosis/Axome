use crate::{
    service::{local_client, machines_changed},
    support::{init_repo, serve_dirs, Daemon},
};
use anyhow::{bail, Result};
use axome_client::{
    transport::IDLE_TIMEOUT,
    wire::{read_frame, read_tagged_frame, write_raw_frame, Frame},
    RemoteClient, RemoteError,
};
use axome_protocol::{
    machines::MachineState,
    pty::{PtyEvent, PtyKind},
    rpc::{EventFrame, HostEventWire, Open, PtyDown, Reply, Request, Response, WireError},
};
use axome_server::serve;
use std::{fs, sync::mpsc, time::Duration};
use tokio::{sync::oneshot, time::timeout};

const WAIT: Duration = Duration::from_secs(15);

async fn paired_hub() -> Result<(Daemon, Daemon, RemoteClient, String)> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let client = local_client(&a).await?;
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
    let project_path = repo.path().to_string_lossy().into_owned();
    let request = Request::FileStat {
        project_path: project_path.clone(),
        file_path: "hello.txt".into(),
    };
    let paired = a.paired_client().await?;
    assert!(matches!(paired.call(Some(&id), &request).await,
        Err(RemoteError::Wire(WireError::Unauthorized {message})) if message == "this client cannot reach other machines"));
    paired.close();
    let (_send, mut rejected) = client.open_stream(Some(&id), Open::Events).await?;
    assert!(matches!(
        read_frame::<Response>(&mut rejected).await?,
        Err(WireError::InvalidArgument { .. })
    ));
    let (_send, mut events) = client.open_stream(None, Open::Events).await?;
    let stat = client
        .call_as(Some(&id), &request, Reply::file_stat)
        .await?;
    assert_eq!(stat.size, b"sentinel\n".len() as u64);
    client
        .call(
            Some(&id),
            &Request::FilesWatchDirs {
                project_path: project_path.clone(),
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
                assert_eq!(event.folder_path, project_path);
                return Ok::<_, RemoteError>(());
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
) -> Result<()> {
    timeout(WAIT, async {
        loop {
            if let EventFrame::HostStatus { host, status } = read_frame(events).await? {
                assert_eq!(host, id);
                assert_eq!(status.state, expected);
                assert_eq!(
                    status.last_error.is_some(),
                    expected == MachineState::Unreachable
                );
                return Ok(());
            }
        }
    })
    .await?
}

#[tokio::test(flavor = "multi_thread")]
async fn loss_fails_requests_and_reconnects_without_another_open() -> Result<()> {
    let (a, b, client, id) = paired_hub().await?;
    let (_send, mut events) = client.open_stream(None, Open::Events).await?;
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
        Err(RemoteError::Wire(WireError::HostUnavailable {host, ..})) if host == id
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
    let client = local_client(&a).await?;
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
        matches!(&result, Err(RemoteError::Wire(WireError::HostUnavailable { host, .. })) if *host == id),
        "{result:?}"
    );
    assert!(started.elapsed() >= IDLE_TIMEOUT - Duration::from_secs(5));
    client.close();
    a.handle.shutdown().await;
    // B stays frozen; dropping it only removes its temp dirs, its thread goes with the process.
    drop(b);
    Ok(())
}
