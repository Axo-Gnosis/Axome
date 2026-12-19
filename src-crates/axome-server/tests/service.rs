use crate::{
    host_ops::settings_barrier,
    support::{next_host_event, serve_dirs, Daemon},
};
use anyhow::Result;
use axome_client::{local, wire::read_frame, Fingerprint, RemoteClient, RemoteError};
use axome_protocol::{
    machines::MachineSource,
    pairing::PairLink,
    rpc::{EventFrame, HostEventWire, Open, Request, WireError},
    settings::RemoteSettings,
};
use axome_server::{auth, serve, AlreadyRunning};
use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt, time::Duration};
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
    assert_eq!(service.fingerprint, daemon.handle.fingerprint.to_string());
    let client = local::connect(&daemon.endpoint, &dirs, &service).await?;
    let view = client.server_config_get().await?;
    assert_eq!(view.machine_id, daemon.handle.fingerprint.id());
    assert!(view.listen_overridden && !view.network);
    assert!(matches!(
        client.server_config_set_network(true).await,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));
    assert!(
        matches!(client.pairing_create(None).await, Err(RemoteError::Wire(WireError::InvalidArgument { message })) if message == r#"Turn on "Allow other machines to connect" first"#)
    );
    let remotes = BTreeMap::from([(
        "test".into(),
        RemoteSettings {
            address: "example.org:7420".into(),
            ..Default::default()
        },
    )]);
    client
        .settings_replace_remotes(BTreeMap::new(), remotes.clone())
        .await?;
    assert!(
        matches!(client.settings_replace_remotes(BTreeMap::new(), BTreeMap::new()).await, Err(RemoteError::Wire(WireError::InvalidArgument { message })) if message == "Remote settings changed; retry")
    );
    client
        .settings_replace_remotes(remotes, BTreeMap::new())
        .await?;
    client.close();
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn paired_loopback_client_is_not_local() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let client = daemon.paired_client().await?;
    assert!(
        matches!(client.server_config_get().await, Err(RemoteError::Wire(WireError::Unauthorized { message })) if message == "only available to clients on this computer")
    );
    for request in [
        Request::MachinePair {
            link: String::new(),
            name: String::new(),
            replace: false,
        },
        Request::MachineRename {
            id: String::new(),
            name: String::new(),
        },
        Request::MachineRemove { id: String::new() },
        Request::DevicesList {},
        Request::DeviceRemove {
            fingerprint: String::new(),
        },
        Request::ServiceQuit {},
    ] {
        // Unauthorized replies close the connection.
        let client = daemon.client().await?;
        assert!(client.machines_list().await?.is_empty());
        assert!(
            matches!(
                client.call(None, &request).await,
                Err(RemoteError::Wire(WireError::Unauthorized { .. }))
            ),
            "{request:?}"
        );
    }
    daemon.handle.shutdown().await;
    Ok(())
}

async fn local_client(daemon: &Daemon) -> Result<RemoteClient> {
    let dirs = serve_dirs(daemon.config.path(), daemon.data.path()).dirs;
    Ok(local::connect(&daemon.endpoint, &dirs, &local::discover(&dirs)?).await?)
}

async fn machines_changed(events: &mut quinn::RecvStream) -> Result<()> {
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
    let key = Fingerprint([7; 32]).to_string();
    fs::write(&extra, format!("{key} operator device\n"))?;
    let daemon = Daemon::start(Some(serde_json::json!({"authorizedKeysFile": extra}))).await?;
    let client = local_client(&daemon).await?;
    let (_send, mut events) = client.open_stream(None, Open::Events).await?;
    settings_barrier(&client, &mut events, None).await?;
    let paired = daemon.paired_client().await?;
    machines_changed(&mut events).await?;
    let devices = client.devices_list().await?;
    assert_eq!(devices.len(), 2);
    assert_eq!(
        devices[0].fingerprint,
        daemon.identity.fingerprint().to_string()
    );
    assert_eq!(devices[0].name, "test-client");
    assert!(!devices[0].declared);
    assert_eq!(devices[1].name, "operator device");
    assert!(devices[1].declared);
    assert!(
        matches!(client.device_remove(key).await, Err(RemoteError::Wire(WireError::InvalidArgument {message})) if message == "declared in configuration")
    );
    client.device_remove(devices[0].fingerprint.clone()).await?;
    machines_changed(&mut events).await?;
    timeout(Duration::from_secs(5), paired.closed()).await?;
    assert_eq!(client.devices_list().await?, devices[1..]);
    assert_eq!(
        fs::metadata(daemon.config.path().join("authorized_keys"))?.mode() & 0o777,
        0o600
    );
    assert!(matches!(
        client.device_remove(devices[0].fingerprint.clone()).await,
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
    let link = PairLink {
        host: b.handle.local_addr.ip().to_string(),
        port: b.handle.local_addr.port(),
        fingerprint: b.handle.fingerprint.to_string(),
        token: auth::write_pairing_token(b.config.path())?,
    }
    .to_string();
    assert!(matches!(
        client.machine_pair(link.clone(), "B".into(), true).await,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));
    let mut machine = client.machine_pair(link.clone(), "B".into(), false).await?;
    machines_changed(&mut events).await?;
    assert_eq!(machine.id, b.handle.fingerprint.id());
    assert_eq!(machine.source, MachineSource::Direct);
    assert_eq!(machine.address, b.handle.local_addr.to_string());
    assert_eq!(observer.machines_list().await?, [machine.clone()]);
    assert_eq!(
        local_client(&b).await?.devices_list().await?[0].fingerprint,
        a.handle.fingerprint.to_string()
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
async fn local_quit_announces_and_stops_service() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let client = local_client(&daemon).await?;
    let observer = daemon.paired_client().await?;
    let (_send, mut events) = observer.open_stream(None, Open::Events).await?;
    settings_barrier(&observer, &mut events, None).await?;
    client.service_quit().await?;
    timeout(Duration::from_secs(5), async {
        daemon.handle.quit_requested().await;
        loop {
            if matches!(
                read_frame(&mut events).await?,
                EventFrame::ServiceStopping { quit: true }
            ) {
                return Ok::<_, RemoteError>(());
            }
        }
    })
    .await??;
    daemon.handle.shutdown().await;
    timeout(Duration::from_secs(5), client.closed()).await?;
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
