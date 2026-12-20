use crate::support::{
    self, init_repo, machines_changed, open_events, root_entries, serve_dirs, wait_closed, Daemon,
    WAIT,
};
use anyhow::{Context, Result};
use axome_client::{local, wire::read_frame, Client, ClientError, Identity};
use axome_protocol::{
    machines::MemberSync,
    rpc::{
        Open, Request, Response, Routed, WireError, MAX_REQUEST_FRAME_BYTES,
        MAX_STREAMS_PER_CONNECTION,
    },
};
use axome_server::pairing;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    time::Duration,
};
use tokio::time::{sleep, timeout};

fn assert_unauthorized<T>(result: Result<T, ClientError>) {
    assert!(matches!(
        result,
        Err(ClientError::Wire(WireError::Unauthorized { .. }))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn unpaired_peers_and_bad_tokens_are_refused() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let folder = tempfile::tempdir()?;
    let folder_path = folder.path().to_string_lossy().into_owned();

    let unpaired = fixture.client().await?;
    assert_unauthorized(root_entries(&unpaired, &folder_path).await);
    wait_closed(&unpaired).await;

    let unpaired = fixture.client().await?;
    let (_send, mut recv) = unpaired
        .open_stream(
            None,
            Open::FileRead {
                folder_path: "relative-path".into(),
                file_path: "unused".into(),
                version: String::new(),
            },
        )
        .await?;
    assert!(matches!(
        timeout(WAIT, read_frame::<Response>(&mut recv)).await??,
        Err(WireError::Unauthorized { .. })
    ));
    wait_closed(&unpaired).await;

    let bad_token = fixture.client().await?;
    assert_unauthorized(bad_token.pair("not-the-token", "intruder", false).await);
    wait_closed(&bad_token).await;

    fs::write(
        fixture.config.path().join("pairing-token"),
        r#"{"token":"expired-token","expires_at":0,"join":false}"#,
    )?;
    let expired_token = fixture.client().await?;
    assert_unauthorized(
        expired_token
            .pair("expired-token", "old client", false)
            .await,
    );
    wait_closed(&expired_token).await;
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pairing_that_cannot_persist_still_consumes_the_token() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    fs::create_dir(fixture.config.path().join("authorized_keys"))?;
    let doomed_token = pairing::write_token(fixture.config.path(), false)?;
    let persistence_failure = fixture.client().await?;
    let result = persistence_failure
        .pair(&doomed_token, "cannot persist", false)
        .await;
    assert!(matches!(
        result,
        Err(ClientError::Wire(WireError::Io { message }))
            if message.contains("persist authorized client")
    ));
    assert!(!fixture.config.path().join("pairing-token").exists());
    persistence_failure.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_join_never_grants_access_even_during_commit() -> Result<()> {
    let daemon = Daemon::start(Some(serde_json::json!({"coordinator": true}))).await?;
    let local = daemon.local_client().await?;
    let client = daemon.client().await?;
    assert_eq!(client.machines_sync(None).await?, MemberSync::NotMember);
    let token = pairing::write_token(daemon.config.path(), true)?;
    let roster = daemon.data.path().join("members.json");
    // Block the roster read after token consumption. Fresh connections see a
    // malformed roster instead of the FIFO, while the original read is pending.
    let (mut fifo, reading) = support::StalledTask::new(roster.clone(), "unused")?;
    let joining = client.pair(&token, "member", true);
    tokio::pin!(joining);
    tokio::select! {
        result = &mut joining => panic!("join finished before reading roster: {result:?}"),
        opened = timeout(WAIT, reading) => opened??,
    }
    fs::remove_file(&roster)?;
    fs::write(&roster, "[")?;
    assert_unauthorized(daemon.client().await?.folder_home().await);
    fifo.unblock()?;
    assert!(joining.await.is_err());
    assert_unauthorized(client.folder_home().await);
    assert!(local.devices_list().await.is_err());
    fs::remove_file(&roster)?;
    assert_unauthorized(daemon.client().await?.pair(&token, "retry", true).await);
    assert_unauthorized(daemon.client().await?.folder_home().await);
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn failed_join_preserves_existing_keys_and_declared_grants_win() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let declared = dir.path().join("keys");
    let daemon = Daemon::start(Some(serde_json::json!({
        "coordinator": true, "authorizedKeysFile": declared,
    })))
    .await?;
    let client = daemon.paired_client().await?;
    let id = daemon.identity.id().to_string();
    let keys = daemon.config.path().join("authorized_keys");
    let direct = fs::read(&keys)?;
    fs::write(&declared, format!("{id} operator\n"))?;
    let roster = daemon.data.path().join("members.json");
    fs::create_dir(&roster)?;
    let token = pairing::write_token(daemon.config.path(), true)?;
    assert!(client.pair(&token, "join", true).await.is_err());
    assert_eq!(fs::read(&keys)?, direct);
    daemon.client().await?.folder_home().await?;
    fs::remove_dir(&roster)?;
    let token = pairing::write_token(daemon.config.path(), true)?;
    client.pair(&token, "join", true).await?;
    let local = daemon.local_client().await?;
    let devices = local.devices_list().await?;
    assert_eq!(devices.len(), 1);
    assert!(devices[0].declared);
    assert!(local.device_remove(id.clone()).await.is_err());
    assert!(local.member_remove(id).await.is_err());
    assert_eq!(local.members_list().await?.len(), 1);
    client.folder_home().await?;
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_persists_a_private_authorized_key() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let token = pairing::write_token(fixture.config.path(), false)?;
    assert_eq!(
        fs::metadata(fixture.config.path().join("pairing-token"))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let pairing_client = fixture.client().await?;
    pairing_client.pair(&token, "test\nlaptop", false).await?;
    assert_eq!(
        fs::read_to_string(fixture.config.path().join("authorized_keys"))?,
        format!("{} test-laptop\n", fixture.identity.id())
    );
    assert_eq!(
        fs::metadata(fixture.config.path().join("authorized_keys"))?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(!fixture.config.path().join("pairing-token").exists());

    // A new connection with the paired key is admitted.
    let client = fixture.client().await?;
    client.folder_home().await?;
    client.close();
    pairing_client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_cannot_pair_with_itself() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let mut link = fixture
        .pair_link(false)
        .await?
        .parse::<axome_protocol::pairing::PairLink>()
        .map_err(anyhow::Error::msg)?;
    link.id = fixture.identity.id().to_string();
    let local = fixture.local_client().await?;
    assert!(matches!(
        local
            .machine_pair(link.to_string(), "wrong".into(), false)
            .await,
        Err(ClientError::Wire(WireError::HostUnavailable { .. }))
    ));
    fixture.handle.shutdown().await;
    Ok(())
}
#[tokio::test(flavor = "multi_thread")]
async fn one_use_token_has_one_winner_across_connections() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let token = pairing::write_token(fixture.config.path(), false)?;
    let first = fixture.client().await?;
    let second = fixture.client_as_new_identity().await?;

    let (first_result, second_result) = tokio::join!(
        first.pair(&token, "first", false),
        second.pair(&token, "second", false)
    );
    assert_eq!(
        usize::from(first_result.is_ok()) + usize::from(second_result.is_ok()),
        1
    );
    let losing_result = if first_result.is_err() {
        first_result
    } else {
        second_result
    };
    assert_unauthorized(losing_result);
    assert_eq!(
        fs::read_to_string(fixture.config.path().join("authorized_keys"))?
            .lines()
            .count(),
        1
    );
    assert!(!fixture.config.path().join("pairing-token").exists());

    fixture.handle.shutdown().await;
    Ok(())
}

/// The fully declarative (sops/agenix) path: both keys provisioned up front, so
/// each side's id is known before the daemon ever starts.

#[tokio::test(flavor = "multi_thread")]
async fn provisioned_keys_admit_without_pairing() -> Result<()> {
    let keys = tempfile::tempdir()?;
    let server_key = keys.path().join("server.pem");
    let server_id = Identity::create(&server_key)?.id();
    let desktop = Identity::create(&keys.path().join("desktop.pem"))?;
    let declared = keys.path().join("authorized");
    fs::write(&declared, format!("{} desktop\n", desktop.id()))?;
    let fixture = Daemon::start(Some(serde_json::json!({
        "identityFile": server_key,
        "authorizedKeysFile": declared,
    })))
    .await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    assert_eq!(fixture.handle.id, server_id);

    let client = fixture
        .connect(&desktop, fixture.handle.network_addr.unwrap())
        .await?;
    let entries = root_entries(&client, &repo.path().to_string_lossy()).await?;
    assert!(entries.iter().any(|entry| entry.name == "src"));
    assert!(!fixture.config.path().join("authorized_keys").exists());

    let undeclared = fixture.client().await?;
    assert_unauthorized(root_entries(&undeclared, &repo.path().to_string_lossy()).await);

    client.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_unauthenticated_open_frame_is_refused_without_dispatch() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let paired = fixture.paired_client().await?;
    let intruder = fixture.client_as_new_identity().await?;

    let (mut send, mut recv) = intruder.connection().open_bi().await?;
    send.write_all(&(MAX_REQUEST_FRAME_BYTES as u32 + 1).to_be_bytes())
        .await?;
    // The daemon may refuse on the header alone, before this byte is written.
    let _ = send.write_all(&[0u8]).await;

    let refused = timeout(WAIT, read_frame::<Response>(&mut recv))
        .await
        .context("oversized unauthenticated frame was not refused promptly")?;
    assert!(matches!(refused, Err(ClientError::Transport(_))));
    // A dispatched request from an unpaired client answers and then closes the
    // connection; a refused header never reaches dispatch, so it stays open.
    assert!(
        timeout(Duration::from_millis(500), intruder.closed())
            .await
            .is_err(),
        "oversized open frame reached dispatch"
    );

    let entries = timeout(WAIT, root_entries(&paired, &repo.path().to_string_lossy()))
        .await
        .context("daemon stopped serving after refusing an oversized frame")??;
    assert!(entries.iter().any(|entry| entry.name == "src"));

    paired.close();
    intruder.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_streams_do_not_starve_paired_requests() -> Result<()> {
    let fixture = Daemon::start(None).await?;
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let idle = fixture.client().await?;
    let paired = fixture.paired_client().await?;
    let body = serde_json::to_vec(&Routed {
        host: None,
        open: Open::Rpc(Request::FileRead {
            folder_path: repo.path().to_string_lossy().into_owned(),
            file_path: "hello.txt".to_owned(),
        }),
    })?;

    let mut idle_streams = Vec::new();
    for _ in 0..MAX_STREAMS_PER_CONNECTION {
        let (mut send, recv) = idle.connection().open_bi().await?;
        send.write_all(&(body.len() as u32).to_be_bytes()).await?;
        send.write_all(&[0, body[0]]).await?;
        idle_streams.push((send, recv));
    }
    sleep(Duration::from_millis(100)).await;

    let entries = timeout(WAIT, root_entries(&paired, &repo.path().to_string_lossy()))
        .await
        .context("idle streams starved a paired request")??;
    assert!(entries.iter().any(|entry| entry.name == "src"));

    drop(idle_streams);
    paired.close();
    idle.close();
    fixture.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_identity_connects_without_pairing() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let dirs = serve_dirs(daemon.config.path(), daemon.data.path()).dirs;
    for file in [
        dirs.service_endpoint_path(),
        dirs.local_client_identity_path(),
    ] {
        assert_eq!(fs::metadata(file)?.mode() & 0o777, 0o600);
    }
    let service = local::discover(&dirs)?;
    assert_eq!(service.address, daemon.handle.local_addr.to_string());
    assert_eq!(service.id, daemon.handle.id.to_string());
    let client = local::connect(&dirs, &service).await?;
    let view = client.server_config_get().await?;
    assert_eq!(view.machine_id, daemon.handle.id.to_string());
    assert!(view.listen_overridden && view.network);
    assert!(matches!(
        client.server_config_set_network(true).await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));
    client.pairing_create(None, false).await?;
    client.close();
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_endpoint_refuses_other_keys() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    if let Ok(client) = daemon
        .connect(&daemon.identity, daemon.handle.local_addr)
        .await
    {
        assert!(!matches!(
            client.folder_home().await,
            Ok(_) | Err(ClientError::Wire(_))
        ));
        timeout(Duration::from_secs(5), client.closed()).await?;
    }
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn network_clients_are_never_local() -> Result<()> {
    // A coordinator, so `MachinesSync` reaches its roster check.
    let daemon = Daemon::start(Some(
        serde_json::json!({"coordinator": true, "tray": false}),
    ))
    .await?;
    daemon.paired_client().await?.close();
    let network = daemon.handle.network_addr.unwrap();
    let dirs = serve_dirs(daemon.config.path(), daemon.data.path()).dirs;
    let local_key = Identity::load(&dirs.local_client_identity_path())?;
    let stranger_dir = tempfile::tempdir()?;
    let stranger = Identity::load_or_generate(stranger_dir.path(), "stranger")?;
    fn denied<T>(response: Result<T, ClientError>, expected: &str) -> bool {
        matches!(response, Err(ClientError::Wire(WireError::Unauthorized { message })) if message == expected)
    }
    // The local-client key means "this computer" only on the loopback
    // listener; over the network it is just another unpaired machine.
    let local_key_client = daemon.connect(&local_key, network).await?;
    assert!(denied(
        local_key_client.folder_home().await,
        "client is not paired with this server"
    ));
    for request in support::local_only_requests() {
        // A denial closes the connection, so each call gets its own.
        for (who, identity, expected) in [
            (
                "unpaired",
                &stranger,
                "client is not paired with this server",
            ),
            (
                "local-client key",
                &local_key,
                "client is not paired with this server",
            ),
            (
                "paired",
                &daemon.identity,
                "only available to clients on this computer",
            ),
        ] {
            let client = daemon.connect(identity, network).await?;
            assert!(
                denied(client.call(None, &request).await, expected),
                "{who}: {request:?}"
            );
        }
    }
    // `MachinesSync` is the one row an unpaired machine besides `Pair` may
    // call: it learns it is not a member, and its addresses are not recorded.
    let unpaired = daemon.connect(&stranger, network).await?;
    assert_eq!(
        unpaired
            .machines_sync(Some(vec!["127.0.0.1:1".into()]))
            .await?,
        MemberSync::NotMember
    );
    assert!(!daemon.data.path().join("members.json").exists());
    assert!(denied(
        unpaired.machines_leave().await,
        "client is not paired with this server"
    ));
    // The paired machine still reaches the rows it may call.
    assert!(daemon.client().await?.machines_list().await?.is_empty());
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_cannot_exhaust_local_connections() -> Result<()> {
    use axome_client::transport::EndpointAddr;
    use axome_server::endpoint::{Network, NetworkOptions};
    let daemon = Daemon::start(None).await?;
    let dir = tempfile::tempdir()?;
    let stranger = Identity::load_or_generate(dir.path(), "stranger")?;
    let network = Network::bind(
        &stranger,
        NetworkOptions {
            listen: None,
            port_mapping: false,
        },
    )
    .await?;
    let target = EndpointAddr::from_parts(
        daemon.handle.id,
        [iroh::TransportAddr::Ip(daemon.handle.network_addr.unwrap())],
    );
    // Hold the whole network budget (128) with connections that never pair.
    let mut held = Vec::new();
    for _ in 0..128 {
        held.push(Client::connect(network.endpoint(), target.clone()).await?);
    }
    assert!(
        Client::connect(network.endpoint(), target.clone())
            .await
            .is_err(),
        "the network budget was not full"
    );
    let client = timeout(Duration::from_secs(10), daemon.local_client()).await??;
    timeout(Duration::from_secs(10), client.folder_home()).await??;
    client.close();
    drop(held);
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_clients_do_not_pair() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let token = axome_server::pairing::write_token(daemon.config.path(), false)?;
    let client = daemon.local_client().await?;
    assert!(matches!(
        client.pair(&token, "local", false).await,
        Err(ClientError::Wire(WireError::InvalidArgument { message })) if message == "clients on this computer do not pair"
    ));
    let keys = daemon.config.path().join("authorized_keys");
    assert!(!keys.exists());
    // The token was not consumed: a machine can still pair with it.
    daemon.client().await?.pair(&token, "peer", false).await?;
    let local_key = Identity::load(
        &serve_dirs(daemon.config.path(), daemon.data.path())
            .dirs
            .local_client_identity_path(),
    )?;
    let authorized = fs::read_to_string(&keys)?;
    assert!(authorized.contains(&daemon.identity.id().to_string()));
    assert!(!authorized.contains(&local_key.id().to_string()));
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn partial_revocation_announces_and_disconnects_after_a_committed_removal() -> Result<()> {
    let daemon = Daemon::start(Some(serde_json::json!({"coordinator": true}))).await?;
    let peer = daemon.pair_client("member", true).await?;
    let local = daemon.local_client().await?;
    let mut events = open_events(&local).await?;
    // Checking/removing writable direct grants fails. Roster removal still
    // commits and the device has no surviving authority.
    fs::create_dir(daemon.config.path().join("authorized_keys"))?;
    assert!(local
        .member_remove(daemon.identity.id().to_string())
        .await
        .is_err());
    machines_changed(&mut events).await?;
    wait_closed(&peer).await;
    assert!(local.members_list().await?.is_empty());
    assert_unauthorized(daemon.client().await?.folder_home().await);
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn removed_device_is_disconnected_and_cannot_reconnect() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let extra = dir.path().join("declared");
    let key = iroh::SecretKey::generate().public().to_string();
    fs::write(&extra, format!("{key} operator device\n"))?;
    let daemon = Daemon::start(Some(serde_json::json!({"authorizedKeysFile": extra}))).await?;
    let client = daemon.local_client().await?;
    let mut events = open_events(&client).await?;
    let paired = daemon.paired_client().await?;
    machines_changed(&mut events).await?;
    let devices = client.devices_list().await?;
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].id, daemon.identity.id().to_string());
    assert_eq!(devices[0].name, "test-client");
    assert!(!devices[0].declared);
    assert_eq!(devices[1].name, "operator device");
    assert!(devices[1].declared);
    assert!(
        matches!(client.device_remove(key).await, Err(ClientError::Wire(WireError::InvalidArgument {message})) if message == "declared in configuration")
    );
    client.device_remove(devices[0].id.clone()).await?;
    machines_changed(&mut events).await?;
    wait_closed(&paired).await;
    assert_eq!(client.devices_list().await?, devices[1..]);
    assert_eq!(
        fs::metadata(daemon.config.path().join("authorized_keys"))?.mode() & 0o777,
        0o600
    );
    assert!(matches!(
        client.device_remove(devices[0].id.clone()).await,
        Err(ClientError::Wire(WireError::NotFound { .. }))
    ));
    assert_unauthorized(daemon.client().await?.machines_list().await);
    daemon.handle.shutdown().await;
    Ok(())
}
