use crate::support::{machines_changed, open_events, serve_dirs, Daemon};
use anyhow::Result;
use axome_client::{client::is_quit, local, ClientError, Identity};
use axome_protocol::{
    machines::MachineSource,
    rpc::{Request, WireError},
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
async fn network_and_coordinator_switches_apply_live() -> Result<()> {
    let daemon = Daemon::start_private().await?;
    let client = daemon.local_client().await?;
    assert!(daemon.handle.network_addr.is_none());
    assert!(!client.server_config_get().await?.network);
    assert!(
        matches!(client.pairing_create(None, false).await, Err(ClientError::Wire(WireError::InvalidArgument { message })) if message == r#"Turn on "Allow other machines to connect" first"#)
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
    let client = coordinator.local_client().await?;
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
    let client = daemon.local_client().await?;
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
    let client = daemon.local_client().await?;
    let taken = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let path = daemon.config.path().join("server.jsonc");
    fs::write(
        &path,
        serde_json::json!({ "listen": taken.local_addr()?.to_string() }).to_string(),
    )?;
    assert!(matches!(
        client.server_config_set_network(true).await,
        Err(ClientError::Wire(WireError::InvalidArgument { message })) if message.starts_with("Cannot listen on")
    ));
    let written: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    assert!(written.get("network").is_none());
    assert!(!client.server_config_get().await?.network);
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn machines_follow_pair_rename_remove_and_hand_edits() -> Result<()> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let client = a.local_client().await?;
    let observer = a.local_client().await?;
    let mut events = open_events(&observer).await?;
    let link = b.pair_link(false).await?;
    assert!(matches!(
        client.machine_pair(link.clone(), "B".into(), true).await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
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
        b.local_client().await?.devices_list().await?[0].id,
        a.handle.id.to_string()
    );
    assert!(matches!(
        client.machine_pair(link.clone(), "B".into(), false).await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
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
        Err(ClientError::Wire(WireError::HostUnavailable { .. }))
    ));
    fs::write(path, saved)?;
    machines_changed(&mut events).await?;
    assert_eq!(observer.machines_list().await?, [machine]);
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn duplicate_ids_never_choose_an_alias_or_spend_the_link() -> Result<()> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let c = Daemon::start(None).await?;
    let client = a.local_client().await?;
    let original = client
        .machine_pair(b.pair_link(false).await?, "B".into(), false)
        .await?;
    b.local_client()
        .await?
        .device_remove(a.handle.id.to_string())
        .await?;
    let link = b.pair_link(false).await?;
    assert!(
        matches!(client.machine_pair(link.clone(), "alias".into(), false).await,
        Err(ClientError::Wire(WireError::InvalidArgument {message})) if message.contains("Rename"))
    );
    client.machine_pair(link, "B".into(), true).await?;
    let replacement = client
        .machine_pair(c.pair_link(false).await?, "B".into(), true)
        .await?;
    assert_eq!(client.machines_list().await?, [replacement.clone()]);
    let mut events = open_events(&client).await?;
    let path = a.config.path().join("settings.jsonc");
    let direct = serde_json::json!({"id":original.id,"addresses":original.addresses});
    let settings = serde_json::json!({"machines": {
        "first":direct,"second":direct,
        "B":{"id":replacement.id,"addresses":replacement.addresses}
    }})
    .to_string();
    fs::write(&path, &settings)?;
    machines_changed(&mut events).await?;
    assert_eq!(client.machines_list().await?, [replacement.clone()]);
    client
        .call(Some(&replacement.id), &Request::FolderHome {})
        .await?;
    assert!(
        matches!(client.call(Some(&original.id), &Request::FolderHome {}).await,
        Err(ClientError::Wire(WireError::HostUnavailable {message,..})) if message.contains("first, second"))
    );
    assert!(matches!(client.machine_remove(original.id).await,
        Err(ClientError::Wire(WireError::InvalidArgument {message})) if message.contains("first, second")));
    assert_eq!(fs::read_to_string(path)?, settings);
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    c.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_local_quit_is_the_close_reason_of_local_connections() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let requester = daemon.local_client().await?;
    let other = daemon.local_client().await?;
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
