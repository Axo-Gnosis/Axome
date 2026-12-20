use crate::{
    host_ops::settings_barrier,
    support::{self, next_host_event, serve_dirs, Daemon},
};
use anyhow::Result;
use axome_client::{client::is_quit, local, wire::read_frame, Identity, RemoteClient, RemoteError};
use axome_protocol::{
    machines::{MachineSource, MemberSync},
    rpc::{EventFrame, HostEventWire, Open, Request, WireError},
};
use axome_server::{serve, AlreadyRunning};
use std::{fs, os::unix::fs::MetadataExt, time::Duration};
use tokio::time::timeout;

#[tokio::test]
async fn contention_precedes_database_open() -> Result<()> {
    let config = tempfile::tempdir()?;
    let data = tempfile::tempdir()?;
    let options = || serve_dirs(config.path(), data.path());
    let dirs = options().dirs;
    let db = dirs.data.join("server.db");
    let lock = fs::File::create(dirs.service_lock_path())?;
    lock.try_lock()?;
    let error = serve(options()).await.err().expect("lock held");
    assert!(error.is::<AlreadyRunning>());
    assert!(!db.exists());
    drop(lock);

    fs::write(dirs.service_endpoint_path(), "stale")?;
    let handle = serve(options()).await?;
    let before = fs::metadata(&db)?;
    let error = serve(options()).await.err().expect("already serving");
    assert_eq!(
        error.to_string(),
        format!(
            "Axome service is already running for this data directory (pid {})",
            std::process::id()
        )
    );
    let after = fs::metadata(&db)?;
    assert_eq!(before.ino(), after.ino());
    assert_eq!(before.modified()?, after.modified()?);
    assert_eq!(local::discover(&dirs)?.pid, std::process::id());
    handle.shutdown().await;
    assert!(!dirs.service_endpoint_path().exists());
    fs::File::options()
        .write(true)
        .open(dirs.service_lock_path())?
        .try_lock()?;
    Ok(())
}

#[tokio::test]
async fn failed_start_leaves_no_engine_or_endpoint() -> Result<()> {
    let config = tempfile::tempdir()?;
    let data = tempfile::tempdir()?;
    let listen = std::net::UdpSocket::bind("127.0.0.1:0")?.local_addr()?;
    let coordinator = Identity::load_or_generate(config.path(), "coordinator")?.id();
    // The relay pin is only checked once the network endpoint is bound, after the engine starts.
    let mirror = data.path().join("membership.json");
    fs::write(
        &mirror,
        serde_json::json!({
            "coordinator_id": coordinator.to_string(),
            "synced_at": "2026-01-01T00:00:00Z",
            "machines": [],
            "relays": [{ "url": "https://relay.invalid", "pin": "not-a-pin" }],
        })
        .to_string(),
    )?;
    let options = || {
        let mut options = serve_dirs(config.path(), data.path());
        options.listen = Some(listen);
        options
    };
    let dirs = options().dirs;
    let error = serve(options()).await.err().expect("bad relay pin");
    assert!(
        format!("{error:#}").contains("certificate pin"),
        "{error:#}"
    );
    std::net::UdpSocket::bind(listen).expect("network endpoint closed");
    assert!(dirs.data.join("server.db").exists());
    // SQLite removes the WAL when the last connection closes, i.e. once the engine is gone.
    timeout(Duration::from_secs(5), async {
        while dirs.data.join("server.db-wal").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("engine dropped its database");

    fs::remove_file(&mirror)?;
    let handle = serve(options()).await?;
    assert_eq!(handle.network_addr, Some(listen));
    handle.shutdown().await;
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
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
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
            Ok(_) | Err(RemoteError::Wire(_))
        ));
        timeout(Duration::from_secs(5), client.closed()).await?;
    }
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn network_and_coordinator_switches_apply_live() -> Result<()> {
    let daemon = Daemon::start_private().await?;
    let client = local_client(&daemon).await?;
    assert!(daemon.handle.network_addr.is_none());
    assert!(!client.server_config_get().await?.network);
    assert!(
        matches!(client.pairing_create(None, false).await, Err(RemoteError::Wire(WireError::InvalidArgument { message })) if message == r#"Turn on "Allow other machines to connect" first"#)
    );
    let view = client.server_config_set_network(true).await?;
    assert!(view.network && !view.restart_required);
    let addr: std::net::SocketAddr = view.listen.parse()?;
    assert_ne!(addr.port(), 0);
    let peer = daemon.connect(&daemon.identity, addr).await?;
    let link = daemon
        .pair_link(false)
        .await?
        .parse::<axome_protocol::pairing::PairLink>()
        .map_err(anyhow::Error::msg)?;
    peer.pair(&link.token, "peer", false).await?;
    peer.folder_home().await?;
    client.folder_home().await?;
    assert!(!client.server_config_set_network(false).await?.network);
    timeout(Duration::from_secs(5), peer.closed()).await?;
    assert!(daemon.connect(&daemon.identity, addr).await.is_err());
    client.folder_home().await?;
    daemon.handle.shutdown().await;

    let coordinator = Daemon::start_private().await?;
    let client = local_client(&coordinator).await?;
    let view = client.server_config_set_coordinator(true).await?;
    assert!(view.network && view.coordinator && !view.restart_required);
    assert!(client.pairing_create(None, true).await?.contains("?join"));
    assert!(client.server_config_set_network(false).await.is_err());
    assert!(client.server_config_set_coordinator(false).await?.network);
    coordinator.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn unchanged_network_switch_keeps_the_listener_after_a_hand_edit() -> Result<()> {
    let daemon = Daemon::start_private().await?;
    let client = local_client(&daemon).await?;
    let bound = client.server_config_set_network(true).await?.listen;
    let moved = std::net::UdpSocket::bind("127.0.0.1:0")?.local_addr()?;
    fs::write(
        daemon.config.path().join("server.jsonc"),
        serde_json::json!({ "listen": moved.to_string(), "network": true }).to_string(),
    )?;
    let view = client.server_config_set_network(true).await?;
    assert!(view.network && view.restart_required);
    assert_eq!(view.listen, bound);
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn failed_network_switch_rolls_back_the_file() -> Result<()> {
    let daemon = Daemon::start_private().await?;
    let client = local_client(&daemon).await?;
    let taken = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let path = daemon.config.path().join("server.jsonc");
    fs::write(
        &path,
        serde_json::json!({ "listen": taken.local_addr()?.to_string() }).to_string(),
    )?;
    assert!(matches!(
        client.server_config_set_network(true).await,
        Err(RemoteError::Wire(WireError::InvalidArgument { message })) if message.starts_with("Cannot listen on")
    ));
    let written: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    assert!(written.get("network").is_none());
    assert!(!client.server_config_get().await?.network);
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
    fn denied<T>(response: Result<T, RemoteError>, expected: &str) -> bool {
        matches!(response, Err(RemoteError::Wire(WireError::Unauthorized { message })) if message == expected)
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
    use axome_client::transport::{EndpointAddr, Network, NetworkOptions};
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
        held.push(RemoteClient::connect(network.endpoint(), target.clone()).await?);
    }
    assert!(
        RemoteClient::connect(network.endpoint(), target.clone())
            .await
            .is_err(),
        "the network budget was not full"
    );
    let client = timeout(Duration::from_secs(10), local_client(&daemon)).await??;
    timeout(Duration::from_secs(10), client.folder_home()).await??;
    client.close();
    drop(held);
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_clients_do_not_pair() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let token = axome_server::auth::write_pairing_token(daemon.config.path(), false)?;
    let client = local_client(&daemon).await?;
    assert!(matches!(
        client.pair(&token, "local", false).await,
        Err(RemoteError::Wire(WireError::InvalidArgument { message })) if message == "clients on this computer do not pair"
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

pub(crate) async fn local_client(daemon: &Daemon) -> Result<RemoteClient> {
    let dirs = serve_dirs(daemon.config.path(), daemon.data.path()).dirs;
    Ok(local::connect(&dirs, &local::discover(&dirs)?).await?)
}

pub(crate) async fn machines_changed(
    events: &mut axome_client::transport::RecvStream,
) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        loop {
            if matches!(
                read_frame(events).await?,
                EventFrame::Host {
                    host: None,
                    event: HostEventWire::MachinesChanged(())
                }
            ) {
                return Ok::<_, RemoteError>(());
            }
        }
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn removed_device_is_disconnected_and_cannot_reconnect() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let extra = dir.path().join("declared");
    let key = iroh::SecretKey::generate().public().to_string();
    fs::write(&extra, format!("{key} operator device\n"))?;
    let daemon = Daemon::start(Some(serde_json::json!({"authorizedKeysFile": extra}))).await?;
    let client = local_client(&daemon).await?;
    let (_send, mut events) = client.open_stream(None, Open::Events).await?;
    settings_barrier(&client, &mut events, None).await?;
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
        matches!(client.device_remove(key).await, Err(RemoteError::Wire(WireError::InvalidArgument {message})) if message == "declared in configuration")
    );
    client.device_remove(devices[0].id.clone()).await?;
    machines_changed(&mut events).await?;
    timeout(Duration::from_secs(5), paired.closed()).await?;
    assert_eq!(client.devices_list().await?, devices[1..]);
    assert_eq!(
        fs::metadata(daemon.config.path().join("authorized_keys"))?.mode() & 0o777,
        0o600
    );
    assert!(matches!(
        client.device_remove(devices[0].id.clone()).await,
        Err(RemoteError::Wire(WireError::NotFound { .. }))
    ));
    let rejected = daemon.client().await?;
    assert!(matches!(
        rejected.machines_list().await,
        Err(RemoteError::Wire(WireError::Unauthorized { .. }))
    ));
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn machines_follow_pair_rename_remove_and_hand_edits() -> Result<()> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let client = local_client(&a).await?;
    let observer = local_client(&a).await?;
    let (_send, mut events) = observer.open_stream(None, Open::Events).await?;
    settings_barrier(&observer, &mut events, None).await?;
    let link = b.pair_link(false).await?;
    assert!(matches!(
        client.machine_pair(link.clone(), "B".into(), true).await,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));
    let mut machine = client.machine_pair(link.clone(), "B".into(), false).await?;
    machines_changed(&mut events).await?;
    assert_eq!(machine.id, b.handle.id.to_string());
    assert_eq!(machine.source, MachineSource::Direct);
    assert_eq!(
        machine.addresses,
        [b.handle.network_addr.unwrap().to_string()]
    );
    assert_eq!(observer.machines_list().await?, [machine.clone()]);
    assert_eq!(
        local_client(&b).await?.devices_list().await?[0].id,
        a.handle.id.to_string()
    );
    assert!(matches!(
        client.machine_pair(link.clone(), "B".into(), false).await,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));
    assert_eq!(client.machine_pair(link, "B".into(), true).await?, machine);
    machines_changed(&mut events).await?;
    client
        .call(Some(&machine.id), &Request::MachinesList {})
        .await?;
    machine.name = "renamed".into();
    client
        .machine_rename(machine.id.clone(), machine.name.clone())
        .await?;
    machines_changed(&mut events).await?;
    assert_eq!(observer.machines_list().await?, [machine.clone()]);
    let path = a.config.path().join("settings.jsonc");
    let saved = fs::read(&path)?;
    client.machine_remove(machine.id.clone()).await?;
    machines_changed(&mut events).await?;
    assert!(observer.machines_list().await?.is_empty());
    assert!(matches!(
        client
            .call(Some(&machine.id), &Request::MachinesList {})
            .await,
        Err(RemoteError::Wire(WireError::HostUnavailable { .. }))
    ));
    fs::write(path, saved)?;
    machines_changed(&mut events).await?;
    assert_eq!(observer.machines_list().await?, [machine]);
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_local_quit_is_the_close_reason_of_local_connections() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let requester = local_client(&daemon).await?;
    let other = local_client(&daemon).await?;
    let machine = daemon.paired_client().await?;
    requester.service_quit().await?;
    // No wait for delivery: the close itself carries the reason.
    daemon.handle.shutdown().await;
    for client in [&requester, &other] {
        let error = timeout(Duration::from_secs(5), client.closed()).await?;
        assert!(is_quit(&error), "{error:?}");
    }
    let error = timeout(Duration::from_secs(5), machine.closed()).await?;
    assert!(!is_quit(&error), "{error:?}");
    Ok(())
}

#[tokio::test]
async fn rename_reaches_another_claimed_client() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let writer = daemon.paired_client().await?;
    let reader = daemon.client().await?;
    let folder = tempfile::tempdir()?;
    let path = folder.path().canonicalize()?.to_string_lossy().into_owned();
    fs::write(folder.path().join("old"), "hello")?;
    reader.folder_claim(path.clone()).await?;
    let (_send, mut events) = reader.open_stream(None, Open::Events).await?;
    settings_barrier(&reader, &mut events, None).await?;
    writer
        .file_rename(path.clone(), "old".into(), "new".into())
        .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let HostEventWire::FileMoved {
                folder_path,
                old_path,
                new_path,
                replace_destination,
            } = next_host_event(&mut events).await?
            {
                assert_eq!(folder_path, path);
                assert_eq!(old_path, format!("{path}/old"));
                assert_eq!(new_path, format!("{path}/new"));
                assert!(!replace_destination);
                return Ok::<(), anyhow::Error>(());
            }
        }
    })
    .await??;
    reader.close();
    writer.close();
    daemon.handle.shutdown().await;
    Ok(())
}
