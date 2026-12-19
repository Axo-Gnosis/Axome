use crate::support::{init_repo, serve_dirs, Daemon};
use anyhow::{bail, Result};
use axome_client::{
    local,
    wire::{read_frame, read_tagged_frame, write_raw_frame, Frame},
    Identity, RemoteClient, RemoteError,
};
use axome_protocol::{
    machines::MachineState,
    pty::{PtyEvent, PtyKind},
    rpc::{EventFrame, HostEventWire, Open, PtyDown, Reply, Request, Response, WireError},
    settings::RemoteSettings,
};
use axome_server::{auth, serve};
use std::{collections::BTreeMap, fs, time::Duration};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(15);

async fn paired_hub() -> Result<(Daemon, Daemon, RemoteClient, String)> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let identity = Identity::load(&a.config.path().join("server.pem"))?;
    let pairing = RemoteClient::connect(
        &a.endpoint,
        b.handle.local_addr,
        &identity,
        b.handle.fingerprint,
    )
    .await?;
    pairing
        .pair(&auth::write_pairing_token(b.config.path())?, "A")
        .await?;
    pairing.close();
    let dirs = serve_dirs(a.config.path(), a.data.path()).dirs;
    let client = local::connect(&a.endpoint, &dirs, &local::discover(&dirs)?).await?;
    let id = b.handle.fingerprint.id();
    client
        .settings_replace_remotes(
            BTreeMap::new(),
            BTreeMap::from([(
                "B".into(),
                RemoteSettings {
                    address: b.handle.local_addr.to_string(),
                    fingerprint: b.handle.fingerprint.to_string(),
                },
            )]),
        )
        .await?;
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
    let run_id = "relay-shell".to_owned();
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
    events: &mut quinn::RecvStream,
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
    options.listen = Some(b.handle.local_addr);
    b.handle.shutdown().await;
    expect_status(&mut events, &id, MachineState::Unreachable).await?;
    // Make a retry fail immediately rather than waiting for the QUIC handshake timeout.
    let remotes = client.settings_get_effective(None).await?.settings.remotes;
    let mut invalid = remotes.clone();
    invalid.get_mut("B").unwrap().address = "missing-port".into();
    client
        .settings_replace_remotes(remotes.clone(), invalid.clone())
        .await?;
    assert!(matches!(
        client.call(Some(&id), &request).await,
        Err(RemoteError::Wire(WireError::HostUnavailable {host, message}))
            if host == id && message.contains("missing-port")
    ));
    expect_status(&mut events, &id, MachineState::Unreachable).await?;
    client.settings_replace_remotes(invalid, remotes).await?;
    let restarted = serve(options).await?;
    expect_status(&mut events, &id, MachineState::Connected).await?;
    client.call(Some(&id), &request).await?;
    client.close();
    a.handle.shutdown().await;
    restarted.shutdown().await;
    Ok(())
}
