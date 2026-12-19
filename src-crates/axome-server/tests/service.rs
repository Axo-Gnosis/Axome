use crate::{
    host_ops::settings_barrier,
    support::{serve_dirs, Daemon},
};
use anyhow::Result;
use axome_client::{local, wire::read_frame, RemoteError};
use axome_protocol::{
    rpc::{HostEventWire, Open, WireError},
    settings::RemoteSettings,
};
use axome_server::{serve, AlreadyRunning};
use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt, time::Duration};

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
    daemon.handle.shutdown().await;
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
    let (_send, mut events) = reader.open_stream(Open::Events).await?;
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
            } = read_frame::<HostEventWire>(&mut events).await?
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
