use crate::{
    host_ops::settings_barrier,
    service::{local_client, machines_changed},
    support::{serve_dirs, Daemon},
};
use anyhow::Result;
use axome_client::{Identity, RemoteClient, RemoteError};
use axome_protocol::{
    machines::MachineSource,
    rpc::{Open, Request, WireError},
};
use axome_server::serve;
use std::{fs, os::unix::fs::MetadataExt, time::Duration};
use tokio::time::timeout;

async fn start(coordinator: bool) -> Result<Daemon> {
    Daemon::start(Some(
        serde_json::json!({"coordinator": coordinator, "tray": false}),
    ))
    .await
}

async fn link(c: &RemoteClient, join: bool) -> Result<String> {
    let link = c.pairing_create(Some("127.0.0.1".into()), join).await?;
    assert_eq!(link.contains("?join"), join);
    Ok(link)
}

async fn joined() -> Result<(Daemon, Daemon, Daemon)> {
    let c = start(true).await?;
    let m1 = start(false).await?;
    let m2 = start(false).await?;
    let coordinator = local_client(&c).await?;
    let one = local_client(&m1).await?;
    let two = local_client(&m2).await?;
    one.machine_pair(link(&coordinator, true).await?, "C".into(), false)
        .await?;
    let (_send, mut events) = one.open_stream(None, Open::Events).await?;
    settings_barrier(&one, &mut events, None).await?;
    two.machine_pair(link(&coordinator, true).await?, "C".into(), false)
        .await?;
    loop {
        machines_changed(&mut events).await?;
        let machines = one.machines_list().await?;
        if machines.len() == 2 {
            assert_eq!(machines[0].source, MachineSource::Direct);
            assert_eq!(machines[0].id, c.handle.id.to_string());
            assert_eq!(machines[1].source, MachineSource::Coordinator);
            assert_eq!(machines[1].id, m2.handle.id.to_string());
            break;
        }
    }
    assert_eq!(coordinator.members_list().await?.len(), 2);
    for (daemon, file) in [(&c, "members.json"), (&m1, "membership.json")] {
        assert_eq!(
            fs::metadata(daemon.data.path().join(file))?.mode() & 0o777,
            0o600
        );
    }
    Ok((c, m1, m2))
}

async fn as_peer(from: &Daemon, to: &Daemon) -> Result<RemoteClient> {
    let identity = Identity::load(&from.config.path().join("server.pem"))?;
    Ok(to
        .connect(&identity, to.handle.network_addr.unwrap())
        .await?)
}

async fn remove(c: &Daemon, m1: &Daemon, m2: &Daemon) -> Result<()> {
    let one = local_client(m1).await?;
    let (_send, mut events) = one.open_stream(None, Open::Events).await?;
    settings_barrier(&one, &mut events, None).await?;
    let peer = as_peer(m2, m1).await?;
    peer.folder_home().await?;
    local_client(c)
        .await?
        .member_remove(m2.handle.id.to_string())
        .await?;
    loop {
        machines_changed(&mut events).await?;
        let machines = one.machines_list().await?;
        if machines.len() == 1 {
            assert_eq!(machines[0].id, c.handle.id.to_string());
            break;
        }
    }
    timeout(Duration::from_secs(5), peer.closed()).await?;
    for target in [m1, c] {
        assert!(matches!(
            as_peer(m2, target).await?.folder_home().await,
            Err(RemoteError::Wire(WireError::Unauthorized { .. }))
        ));
    }
    dropped_list(m2, m1).await
}

/// The coordinator answers the removed machine `NotMember`, so it drops its
/// copy of the list and stops admitting the list's other machines.
async fn dropped_list(removed: &Daemon, peer: &Daemon) -> Result<()> {
    let client = local_client(removed).await?;
    timeout(Duration::from_secs(30), async {
        while client.membership_get().await?.is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, RemoteError>(())
    })
    .await??;
    assert!(!removed.data.path().join("membership.json").exists());
    assert!(matches!(
        as_peer(peer, removed).await?.folder_home().await,
        Err(RemoteError::Wire(WireError::Unauthorized { .. }))
    ));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn members_route_directly_and_removal_propagates_by_event() -> Result<()> {
    let (c, m1, m2) = joined().await?;
    local_client(&m1)
        .await?
        .call(Some(&m2.handle.id.to_string()), &Request::FolderHome {})
        .await?;
    remove(&c, &m1, &m2).await?;
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    m2.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn cached_members_still_connect_and_reconnect_picks_up_removal() -> Result<()> {
    let (mut c, m1, m2) = joined().await?;
    let mut options = serve_dirs(c.config.path(), c.data.path());
    options.listen = c.handle.network_addr;
    c.handle.shutdown().await;
    for (from, to) in [(&m1, &m2), (&m2, &m1)] {
        local_client(from)
            .await?
            .call(Some(&to.handle.id.to_string()), &Request::FolderHome {})
            .await?;
    }
    c.handle = serve(options).await?;
    remove(&c, &m1, &m2).await?;
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    m2.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_the_coordinator_off_and_on_keeps_every_list() -> Result<()> {
    let (c, m1, m2) = joined().await?;
    let coordinator = local_client(&c).await?;
    let one = local_client(&m1).await?;
    let before = one.membership_get().await?.unwrap().synced_at;
    // Switching off announces a machines change, so members sync at once and
    // hear "not a coordinator": a failure that keeps the cache.
    coordinator.server_config_set_coordinator(false).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    for member in [&m1, &m2] {
        assert!(local_client(member)
            .await?
            .membership_get()
            .await?
            .is_some());
        assert_eq!(local_client(member).await?.machines_list().await?.len(), 2);
    }
    coordinator.server_config_set_coordinator(true).await?;
    timeout(Duration::from_secs(30), async {
        while one.membership_get().await?.unwrap().synced_at == before {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, RemoteError>(())
    })
    .await??;
    remove(&c, &m1, &m2).await?;
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    m2.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_offline_at_removal_drops_its_list_on_reconnect() -> Result<()> {
    let (c, m1, mut m2) = joined().await?;
    let mut options = serve_dirs(m2.config.path(), m2.data.path());
    options.listen = m2.handle.network_addr;
    let id = m2.handle.id.to_string();
    m2.handle.shutdown().await;
    local_client(&c).await?.member_remove(id).await?;
    m2.handle = serve(options).await?;
    dropped_list(&m2, &m1).await?;
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    m2.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn direct_pair_does_not_join_and_a_member_cannot_join_again() -> Result<()> {
    let c = start(true).await?;
    let m1 = start(false).await?;
    let coordinator = local_client(&c).await?;
    let one = local_client(&m1).await?;
    one.machine_pair(link(&coordinator, false).await?, "C".into(), false)
        .await?;
    assert!(one.membership_get().await?.is_none());
    assert!(coordinator.members_list().await?.is_empty());
    one.machine_pair(link(&coordinator, true).await?, "C".into(), true)
        .await?;
    assert_eq!(coordinator.members_list().await?.len(), 1);
    assert!(
        matches!(one.machine_pair(link(&coordinator, true).await?, "other".into(), false).await,
        Err(RemoteError::Wire(WireError::InvalidArgument {message})) if message == "Already managed by C. Leave it first.")
    );
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    Ok(())
}
