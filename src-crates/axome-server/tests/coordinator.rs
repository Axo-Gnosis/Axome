use crate::support::{machines_changed, open_events, serve_dirs, wait_closed, Daemon};
use anyhow::Result;
use axome_client::{Client, ClientError, Identity};
use axome_protocol::{
    machines::{MachineSource, MemberSync},
    rpc::{Request, WireError},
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

async fn link(c: &Client, join: bool) -> Result<String> {
    let link = c.pairing_create(Some("127.0.0.1".into()), join).await?;
    assert_eq!(link.contains("?join"), join);
    Ok(link)
}

async fn joined() -> Result<(Daemon, Daemon, Daemon)> {
    let c = start(true).await?;
    let m1 = start(false).await?;
    let m2 = start(false).await?;
    let coordinator = c.local_client().await?;
    let one = m1.local_client().await?;
    let two = m2.local_client().await?;
    one.machine_pair(link(&coordinator, true).await?, "C".into(), false)
        .await?;
    let mut events = open_events(&one).await?;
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

async fn as_peer(from: &Daemon, to: &Daemon) -> Result<Client> {
    let identity = Identity::load(&from.config.path().join("server.pem"))?;
    Ok(to
        .connect(&identity, to.handle.network_addr.unwrap())
        .await?)
}

async fn remove(c: &Daemon, m1: &Daemon, m2: &Daemon) -> Result<()> {
    let one = m1.local_client().await?;
    let mut events = open_events(&one).await?;
    let peer = as_peer(m2, m1).await?;
    peer.folder_home().await?;
    c.local_client()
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
    wait_closed(&peer).await;
    for target in [m1, c] {
        assert!(matches!(
            as_peer(m2, target).await?.folder_home().await,
            Err(ClientError::Wire(WireError::Unauthorized { .. }))
        ));
    }
    dropped_list(m2, m1).await
}

/// The coordinator answers the removed machine `NotMember`, so it drops its
/// copy of the list and stops admitting the list's other machines.
async fn dropped_list(removed: &Daemon, peer: &Daemon) -> Result<()> {
    let client = removed.local_client().await?;
    timeout(Duration::from_secs(30), async {
        while client.membership_get().await?.is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, ClientError>(())
    })
    .await??;
    assert!(!removed.data.path().join("membership.json").exists());
    assert!(matches!(
        as_peer(peer, removed).await?.folder_home().await,
        Err(ClientError::Wire(WireError::Unauthorized { .. }))
    ));
    Ok(())
}

#[tokio::test]
async fn roster_alone_survives_restart_and_device_removal_revokes_it() -> Result<()> {
    let c = start(true).await?;
    let key = c.identity.id().to_string();
    c.pair_client("member", true).await?;
    assert!(!c.config.path().join("authorized_keys").exists());
    let c = c.restart().await?;
    let peer = c.client().await?;
    peer.folder_home().await?;
    let local = c.local_client().await?;
    let devices = local.devices_list().await?;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, key);
    local.device_remove(key).await?;
    wait_closed(&peer).await;
    assert!(local.devices_list().await?.is_empty());
    assert!(local.members_list().await?.is_empty());
    assert!(matches!(
        c.client().await?.folder_home().await,
        Err(ClientError::Wire(WireError::Unauthorized { .. }))
    ));
    c.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn leave_retries_failed_grant_handoff_and_retains_both_direct_settings() -> Result<()> {
    let c = start(true).await?;
    let m = start(false).await?;
    let coordinator = c.local_client().await?;
    let member = m.local_client().await?;
    member
        .machine_pair(c.pair_link(true).await?, "C".into(), false)
        .await?;
    let peer = as_peer(&m, &c).await?;
    let keys = c.config.path().join("authorized_keys");
    fs::create_dir(&keys)?;
    assert!(member.membership_leave().await.is_err());
    assert!(member.membership_get().await?.is_some());
    assert_eq!(coordinator.members_list().await?.len(), 1);
    peer.folder_home().await?;
    fs::remove_dir(&keys)?;
    // Even a hand-edited final line without a newline must survive the handoff.
    let old = c.identity.id();
    fs::write(&keys, format!("{old} other"))?;
    member.membership_leave().await?;
    assert!(member.membership_get().await?.is_none());
    assert!(coordinator.members_list().await?.is_empty());
    assert_eq!(coordinator.devices_list().await?.len(), 2);
    assert_eq!(
        member.machines_list().await?[0].source,
        MachineSource::Direct
    );
    peer.folder_home().await?;
    assert_eq!(peer.machines_sync(None).await?, MemberSync::NotMember);
    as_peer(&m, &c).await?.folder_home().await?;
    c.handle.shutdown().await;
    m.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn outgoing_only_members_have_access_but_no_reverse_destination() -> Result<()> {
    let c = start(true).await?;
    let listener = start(false).await?;
    let private = Daemon::start_private().await?;
    let one = listener.local_client().await?;
    let two = private.local_client().await?;
    let id = private.handle.id.to_string();
    one.machine_pair(c.pair_link(true).await?, "C".into(), false)
        .await?;
    let mut events = open_events(&one).await?;
    two.machine_pair(c.pair_link(true).await?, "C".into(), false)
        .await?;
    while !axome_server::auth::is_authorized(
        listener.config.path(),
        listener.data.path(),
        private.handle.id,
        None,
    ) {
        machines_changed(&mut events).await?;
    }
    assert!(!one.machines_list().await?.iter().any(|m| m.id == id));
    let target = listener.handle.id.to_string();
    let request = Request::FolderHome {};
    let outbound = || two.call(Some(&target), &request);
    outbound().await?;
    for listening in [true, false] {
        two.server_config_set_network(listening).await?;
        while one.machines_list().await?.iter().any(|m| m.id == id) != listening {
            machines_changed(&mut events).await?;
        }
        outbound().await?;
    }
    let peer = as_peer(&private, &listener).await?;
    peer.folder_home().await?;
    c.local_client().await?.member_remove(id).await?;
    wait_closed(&peer).await;
    assert!(matches!(
        as_peer(&private, &listener).await?.folder_home().await,
        Err(ClientError::Wire(WireError::Unauthorized { .. }))
    ));
    c.handle.shutdown().await;
    listener.handle.shutdown().await;
    private.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn relay_only_destination_reserves_its_label_before_token_use() -> Result<()> {
    let c = start(true).await?;
    let coordinator_id = c.handle.id.to_string();
    let peer = c.pair_client("Reserved", true).await?;
    peer.machines_sync(Some(Vec::new())).await?;
    let member = start(false).await?;
    member
        .local_client()
        .await?
        .machine_pair(c.pair_link(true).await?, "C".into(), false)
        .await?;
    // The persisted mirror must reserve the name even with the coordinator offline.
    c.handle.shutdown().await;
    let member = member.restart().await?;
    let local = member.local_client().await?;
    assert!(local
        .machines_list()
        .await?
        .iter()
        .any(|m| m.name == "Reserved" && m.addresses.is_empty()));
    assert!(matches!(
        local
            .machine_rename(coordinator_id, "Reserved".into())
            .await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));
    let target = start(false).await?;
    let invitation = target.pair_link(false).await?;
    assert!(matches!(
        local
            .machine_pair(invitation.clone(), "Reserved".into(), false)
            .await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));
    local
        .machine_pair(invitation, "Available".into(), false)
        .await?;
    target.handle.shutdown().await;
    member.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_to_managed_fallback_and_independent_grant_survive_changes() -> Result<()> {
    let (c, m1, m2) = joined().await?;
    let one = m1.local_client().await?;
    let id = m2.handle.id.to_string();
    one.machine_pair(m2.pair_link(false).await?, "Other".into(), false)
        .await?;
    assert_eq!(one.machines_list().await?.len(), 2);
    one.call(Some(&id), &Request::FolderHome {}).await?;
    one.machine_remove(id.clone()).await?;
    assert!(one
        .machines_list()
        .await?
        .iter()
        .any(|m| m.id == id && m.source == MachineSource::Coordinator));
    one.call(Some(&id), &Request::FolderHome {}).await?;
    let peer = as_peer(&m1, &m2).await?;
    peer.folder_home().await?;
    let two = m2.local_client().await?;
    let mut events = open_events(&two).await?;
    c.local_client()
        .await?
        .member_remove(m1.handle.id.to_string())
        .await?;
    while two.machines_list().await?.len() != 1 {
        machines_changed(&mut events).await?;
    }
    peer.folder_home().await?;
    as_peer(&m1, &m2).await?.folder_home().await?;
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    m2.handle.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn members_route_directly_and_removal_propagates_by_event() -> Result<()> {
    let (c, m1, m2) = joined().await?;
    m1.local_client()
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
        from.local_client()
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
    let coordinator = c.local_client().await?;
    let one = m1.local_client().await?;
    let before = one.membership_get().await?.unwrap().synced_at;
    // Switching off announces a machines change, so members sync at once and
    // hear "not a coordinator": a failure that keeps the cache.
    let live = as_peer(&m1, &c).await?;
    coordinator.server_config_set_coordinator(false).await?;
    live.folder_home().await?;
    let fresh = as_peer(&m1, &c).await?;
    fresh.folder_home().await?;
    assert!(matches!(
        fresh.machines_sync(None).await,
        Err(ClientError::Wire(WireError::Unauthorized { .. }))
    ));
    assert_eq!(coordinator.devices_list().await?.len(), 2);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    for member in [&m1, &m2] {
        assert!(member
            .local_client()
            .await?
            .membership_get()
            .await?
            .is_some());
        assert_eq!(member.local_client().await?.machines_list().await?.len(), 2);
    }
    coordinator.server_config_set_coordinator(true).await?;
    timeout(Duration::from_secs(30), async {
        while one.membership_get().await?.unwrap().synced_at == before {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, ClientError>(())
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
    c.local_client().await?.member_remove(id).await?;
    m2.handle = serve(options).await?;
    dropped_list(&m2, &m1).await?;
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    m2.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_save_failure_reports_the_coordinators_committed_join() -> Result<()> {
    let c = start(true).await?;
    let member = start(false).await?;
    let local = member.local_client().await?;
    // Resolution ignores a malformed section; writing must refuse to overwrite it.
    fs::write(
        member.config.path().join("settings.jsonc"),
        r#"{"machines":[]}"#,
    )?;
    let invitation = c.pair_link(true).await?;
    let token = invitation
        .parse::<axome_protocol::pairing::PairLink>()
        .map_err(anyhow::Error::msg)?
        .token;
    assert!(
        matches!(local.machine_pair(invitation, "C".into(), false).await,
        Err(ClientError::Wire(WireError::JoinAccepted { message }))
        if message.contains("coordinator accepted") && !message.contains(&token))
    );
    assert_eq!(c.local_client().await?.members_list().await?.len(), 1);
    assert!(local.membership_get().await?.is_none());
    as_peer(&member, &c).await?.folder_home().await?;
    c.handle.shutdown().await;
    member.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn direct_pair_does_not_join_and_a_member_cannot_join_again() -> Result<()> {
    let c = start(true).await?;
    let m1 = start(false).await?;
    let coordinator = c.local_client().await?;
    let one = m1.local_client().await?;
    one.machine_pair(link(&coordinator, false).await?, "C".into(), false)
        .await?;
    assert!(one.membership_get().await?.is_none());
    assert!(coordinator.members_list().await?.is_empty());
    one.machine_pair(link(&coordinator, true).await?, "C".into(), true)
        .await?;
    assert_eq!(coordinator.members_list().await?.len(), 1);
    assert!(
        matches!(one.machine_pair(link(&coordinator, true).await?, "other".into(), false).await,
        Err(ClientError::Wire(WireError::InvalidArgument {message})) if message == "Already managed by C. Leave it first.")
    );
    assert_eq!(coordinator.devices_list().await?.len(), 1);
    let peer = as_peer(&m1, &c).await?;
    peer.folder_home().await?;
    coordinator.member_remove(m1.handle.id.to_string()).await?;
    wait_closed(&peer).await;
    assert!(coordinator.devices_list().await?.is_empty());
    c.handle.shutdown().await;
    m1.handle.shutdown().await;
    Ok(())
}
