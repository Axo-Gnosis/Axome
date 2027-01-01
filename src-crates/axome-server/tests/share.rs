use crate::support::{machines_changed, open_events, relay, wait_closed, Daemon, WAIT};
use anyhow::{anyhow, Result};
use axome_client::{
    transport::EndpointAddr,
    wire::{read_frame, read_frame_with_limit, write_frame_with_limit, write_raw_frame_parts},
    ClientError, Identity,
};
use axome_protocol::{
    pairing::PairLink,
    rpc::{EventFrame, HostEventWire, Open, Request, Response, WireError, MAX_FRAME_BYTES},
    server_config::RelayConfig,
    share::{
        ArtifactCsp, ArtifactDetail, ArtifactExpiry, ArtifactFileEntry, ShareControlReply,
        ShareControlRequest, ShareHostSource, SHARE_ALPN,
    },
};
use axome_server::endpoint::{Network, NetworkOptions};
use axome_share::{
    config::{ShareConfig, ShareDirs},
    RunningShareDaemon,
};
use iroh::Watcher;
use std::{collections::HashMap, fs, net::Ipv4Addr, os::unix::fs::MetadataExt, time::Duration};
use tokio::time::timeout;

async fn start_server(coordinator: bool) -> Result<Daemon> {
    Daemon::start(Some(
        serde_json::json!({"coordinator": coordinator, "tray": false}),
    ))
    .await
}

async fn start_share() -> Result<(tempfile::TempDir, RunningShareDaemon)> {
    let tmp = tempfile::tempdir()?;
    let mut cfg = ShareConfig::default();
    cfg.base_domain = "share.example.test".into();
    cfg.listen = "127.0.0.1:0".parse()?;
    cfg.http_listen = "127.0.0.1:0".parse()?;
    let daemon = axome_share::start_daemon(ShareDirs::under(tmp.path()), cfg).await?;
    Ok((tmp, daemon))
}

async fn share_rpc(
    conn: &iroh::endpoint::Connection,
    req: &ShareControlRequest,
) -> Result<ShareControlReply> {
    let (mut send, mut recv) = conn.open_bi().await?;
    write_frame_with_limit(&mut send, req, MAX_FRAME_BYTES).await?;
    send.finish()?;
    Ok(read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES).await?)
}

async fn publish_as_identity(
    identity: &Identity,
    share: &RunningShareDaemon,
    existing_id: Option<&str>,
    custom_slug: Option<&str>,
    title: &str,
    files: Vec<(&str, &str, bool, Vec<u8>)>,
) -> Result<ShareControlReply> {
    let network = Network::bind(
        identity,
        NetworkOptions {
            listen: None,
            port_mapping: false,
        },
    )
    .await?;
    let addr = EndpointAddr::from_parts(
        share.machine_id(),
        [iroh::TransportAddr::Ip(share.endpoint().bound_sockets()[0])],
    );
    let conn = network.endpoint().connect(addr, SHARE_ALPN).await?;

    let mut entries = Vec::new();
    let mut by_hash = HashMap::new();
    for (path, content_type, is_entry, bytes) in files {
        let hash = blake3::hash(&bytes).to_hex().to_string();
        entries.push(ArtifactFileEntry {
            path: path.into(),
            blake3: hash.clone(),
            size: bytes.len() as u64,
            content_type: content_type.into(),
            is_entry,
        });
        by_hash.insert(hash, bytes);
    }

    let plan = match share_rpc(
        &conn,
        &ShareControlRequest::PublishBegin {
            existing_id: existing_id.map(str::to_owned),
            custom_slug: custom_slug.map(str::to_owned),
            title: title.into(),
            note: None,
            csp: ArtifactCsp::SelfContained,
            spa_fallback: false,
            expiry: Some(ArtifactExpiry::Days7),
            password: None,
            project: None,
            publisher_machine: "test".into(),
            source_session_id: None,
            files: entries,
        },
    )
    .await?
    {
        ShareControlReply::PublishPlan(plan) => plan,
        other => {
            conn.close(0u32.into(), b"done");
            network.endpoint().close().await;
            return Ok(other);
        }
    };

    let blob_limit = usize::try_from(plan.max_artifact_bytes).unwrap_or(usize::MAX);
    for hash in plan.missing_hashes {
        let bytes = by_hash
            .get(&hash)
            .ok_or_else(|| anyhow!("missing staged hash {hash}"))?;
        let (mut send, mut recv) = conn.open_bi().await?;
        write_frame_with_limit(
            &mut send,
            &ShareControlRequest::UploadBlob {
                upload_id: plan.upload_id.clone(),
                blake3: hash,
                size: bytes.len() as u64,
            },
            MAX_FRAME_BYTES,
        )
        .await?;
        write_raw_frame_parts(&mut send, &[], bytes, blob_limit).await?;
        send.finish()?;
        match read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES).await? {
            ShareControlReply::BlobUploaded => {}
            other => {
                conn.close(0u32.into(), b"done");
                network.endpoint().close().await;
                return Ok(other);
            }
        }
    }

    let reply = share_rpc(
        &conn,
        &ShareControlRequest::PublishCommit {
            upload_id: plan.upload_id,
        },
    )
    .await?;
    conn.close(0u32.into(), b"done");
    network.endpoint().close().await;
    Ok(reply)
}

async fn shares_changed(events: &mut axome_client::transport::RecvStream) -> Result<()> {
    timeout(WAIT, async {
        loop {
            if matches!(
                read_frame::<EventFrame>(events).await?,
                EventFrame::Host {
                    host: None,
                    event: HostEventWire::SharesChanged(())
                }
            ) {
                return Ok::<_, anyhow::Error>(());
            }
        }
    })
    .await?
}

fn unwrap_published(reply: ShareControlReply) -> Result<ArtifactDetail> {
    match reply {
        ShareControlReply::Artifact(detail) => Ok(detail),
        other => Err(anyhow!("expected Artifact, got {other:?}")),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_pair_publish_manage_and_slug_taken_round_trip() -> Result<()> {
    let (_share_tmp, share) = start_share().await?;
    let server = start_server(false).await?;
    let local = server.local_client().await?;
    let mut events = open_events(&local).await?;

    let link = share.create_pair_link(Some("127.0.0.1"))?;
    let host = local
        .share_host_pair(link, "Personal".into(), false)
        .await?;
    shares_changed(&mut events).await?;
    assert_eq!(host.id, share.machine_id().to_string());
    assert_eq!(host.name, "Personal");
    assert_eq!(host.source, ShareHostSource::Direct);
    assert!(host.is_default);
    assert_eq!(
        fs::metadata(server.config.path().join("share_hosts.json"))?.mode() & 0o777,
        0o600
    );

    let hosts = local.share_hosts_list().await?;
    assert_eq!(hosts, vec![host.clone()]);

    let status = local.share_host_test(host.id.clone()).await?;
    assert!(status.connected);
    assert_eq!(status.active_artifacts, 0);

    let server_identity = Identity::load(&server.config.path().join("server.pem"))?;
    let v1 = unwrap_published(
        publish_as_identity(
            &server_identity,
            &share,
            None,
            Some("alpha-app"),
            "Alpha v1",
            vec![("index.html", "text/html", true, b"<h1>v1</h1>".to_vec())],
        )
        .await?,
    )?;
    assert_eq!(v1.summary.id, "alpha-app");
    assert_eq!(v1.summary.active_version, 1);

    let v2 = unwrap_published(
        publish_as_identity(
            &server_identity,
            &share,
            Some("alpha-app"),
            None,
            "Alpha v2",
            vec![("index.html", "text/html", true, b"<h1>v2</h1>".to_vec())],
        )
        .await?,
    )?;
    assert_eq!(v2.summary.active_version, 2);

    let other = unwrap_published(
        publish_as_identity(
            &server_identity,
            &share,
            None,
            Some("beta-app"),
            "Beta",
            vec![("index.html", "text/html", true, b"<h1>beta</h1>".to_vec())],
        )
        .await?,
    )?;
    assert_eq!(other.summary.id, "beta-app");

    let list = local.share_artifacts_list(Some(host.id.clone())).await?;
    assert_eq!(list.len(), 2);

    let detail = local
        .share_artifact_inspect(host.id.clone(), "alpha-app".into())
        .await?;
    assert_eq!(detail.versions.len(), 2);

    let slug_err = local
        .share_artifact_update(
            host.id.clone(),
            "alpha-app".into(),
            None,
            Some("beta-app".into()),
            None,
            false,
        )
        .await;
    assert!(
        matches!(slug_err, Err(ClientError::Wire(WireError::ShareSlugTaken { ref slug, .. })) if slug == "beta-app"),
        "expected ShareSlugTaken, got {slug_err:?}"
    );

    let rolled = local
        .share_artifact_rollback(host.id.clone(), "alpha-app".into(), 1)
        .await?;
    assert_eq!(rolled.summary.active_version, 1);

    let download_dir = tempfile::tempdir()?;
    local
        .share_artifact_download(
            host.id.clone(),
            "alpha-app".into(),
            download_dir.path().to_string_lossy().into_owned(),
        )
        .await?;
    assert_eq!(
        fs::read(download_dir.path().join("index.html"))?,
        b"<h1>v1</h1>"
    );

    local
        .share_artifact_revoke(host.id.clone(), "alpha-app".into())
        .await?;
    let remaining = local.share_artifacts_list(Some(host.id.clone())).await?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, "beta-app");

    local.share_host_remove(host.id).await?;
    assert!(local.share_hosts_list().await?.is_empty());

    server.handle.shutdown().await;
    share.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn coordinator_share_host_sync_and_revocation() -> Result<()> {
    let (_share_tmp, share) = start_share().await?;
    let coord = start_server(true).await?;
    let member = start_server(false).await?;
    let coord_local = coord.local_client().await?;
    let member_local = member.local_client().await?;

    let mut member_events = open_events(&member_local).await?;
    let join_link = coord.pair_link(true).await?;
    member_local
        .machine_pair(join_link, "Coord".into(), false)
        .await?;
    machines_changed(&mut member_events).await?;

    // Coordinator pairs axome-share with share_with_fleet: true.
    let share_link = share.create_pair_link(Some("127.0.0.1"))?;
    let paired_host = coord_local
        .share_host_pair(share_link, "FleetShare".into(), true)
        .await?;
    assert_eq!(paired_host.source, ShareHostSource::Direct);

    // Must live in coordinator_share_hosts.json, NEVER members.json.
    let members = coord_local.members_list().await?;
    assert!(
        members
            .iter()
            .all(|m| m.id != share.machine_id().to_string()),
        "share host leaked into members.json"
    );

    // Member syncs MemberList.share_hosts and sees the host with source Coordinator.
    timeout(Duration::from_secs(10), async {
        loop {
            let hosts = member_local.share_hosts_list().await?;
            if let Some(h) = hosts.first() {
                assert_eq!(h.id, share.machine_id().to_string());
                assert_eq!(h.source, ShareHostSource::Coordinator);
                assert!(h.is_default);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;

    // Wait for axome-share to sync publishers.json containing the member id.
    let member_id = member.handle.id.to_string();
    let publishers_path = share_tmp_publishers(&_share_tmp);
    timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(raw) = fs::read_to_string(&publishers_path) {
                if raw.contains(&member_id) {
                    return Ok::<_, anyhow::Error>(());
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;

    // Member publishes directly to axome-share.
    let member_identity = Identity::load(&member.config.path().join("server.pem"))?;
    let published = unwrap_published(
        publish_as_identity(
            &member_identity,
            &share,
            None,
            Some("fleet-doc"),
            "Fleet Doc",
            vec![("index.html", "text/html", true, b"<h1>fleet</h1>".to_vec())],
        )
        .await?,
    )?;
    assert_eq!(published.summary.id, "fleet-doc");

    // Revoking member on coordinator triggers MachinesChanged -> axome-share refreshes publishers.json.
    coord_local.member_remove(member_id.clone()).await?;
    timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(raw) = fs::read_to_string(&publishers_path) {
                if !raw.contains(&member_id) {
                    return Ok::<_, anyhow::Error>(());
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;

    // Revoked member is now rejected by axome-share.
    let denied = publish_as_identity(
        &member_identity,
        &share,
        None,
        Some("after-revoke"),
        "Denied",
        vec![("index.html", "text/html", true, b"<h1>no</h1>".to_vec())],
    )
    .await?;
    assert!(
        matches!(
            denied,
            ShareControlReply::Error(WireError::Unauthorized { .. })
        ),
        "expected Unauthorized after revocation, got {denied:?}"
    );

    member.handle.shutdown().await;
    coord.handle.shutdown().await;
    share.shutdown().await;
    Ok(())
}

fn share_tmp_publishers(tmp: &tempfile::TempDir) -> std::path::PathBuf {
    tmp.path().join("data").join("publishers.json")
}

#[tokio::test(flavor = "multi_thread")]
async fn share_host_has_strict_one_way_trust_on_coordinator() -> Result<()> {
    let (share_tmp, share) = start_share().await?;
    let coord = start_server(true).await?;
    let coord_local = coord.local_client().await?;
    let mut coord_events = open_events(&coord_local).await?;

    let share_link = share.create_pair_link(Some("127.0.0.1"))?;
    coord_local
        .share_host_pair(share_link, "FleetShare".into(), true)
        .await?;

    // Load axome-share's identity key and connect directly to coordinator on axome/2.
    let share_identity = Identity::load(&share_tmp.path().join("config").join("share.pem"))?;
    async fn as_share(coord: &Daemon, id: &Identity) -> Result<axome_client::Client, ClientError> {
        coord.connect(id, coord.handle.network_addr.unwrap()).await
    }

    // 1. SharePublishersSync succeeds and returns coordinator's id.
    let client = as_share(&coord, &share_identity).await?;
    let publishers = client.share_publishers_sync().await?;
    assert!(publishers.contains(&coord.handle.id.to_string()));

    // 2. Open::Events succeeds and forwards MachinesChanged, NEVER SharesChanged.
    let mut events = open_events(&client).await?;
    let member = start_server(false).await?;
    // Setting default to itself emits SharesChanged without MachinesChanged.
    coord_local
        .share_host_set_default(share.machine_id().to_string())
        .await?;
    shares_changed(&mut coord_events).await?;
    // Now add a member -> emits MachinesChanged.
    member
        .local_client()
        .await?
        .machine_pair(coord.pair_link(true).await?, "Coord".into(), false)
        .await?;
    let next_event = timeout(WAIT, read_frame::<EventFrame>(&mut events)).await??;
    assert!(
        matches!(
            next_event,
            EventFrame::Host {
                host: None,
                event: HostEventWire::MachinesChanged(())
            }
        ),
        "expected only MachinesChanged on share host events stream, got {next_event:?}"
    );

    // 3. Every other RPC MUST hard-reject ShareHost with Unauthorized.
    let forbidden_rpcs = vec![
        Request::MachinesSync { addresses: None },
        Request::ChatsList {},
        Request::FileRead {
            folder_path: "/tmp".into(),
            file_path: "x".into(),
        },
        Request::ShellStart {
            run_id: "r1".into(),
            folder_path: "/tmp".into(),
            preset: None,
            cols: 80,
            rows: 24,
        },
        Request::Pair {
            token: "bad".into(),
            name: "evil".into(),
            join: false,
        },
    ];
    for req in forbidden_rpcs {
        let c = as_share(&coord, &share_identity).await?;
        let res = c.call(None, &req).await;
        assert!(
            matches!(res, Err(ClientError::Wire(WireError::Unauthorized { .. }))),
            "expected Unauthorized for {req:?}, got {res:?}"
        );
        wait_closed(&c).await;
    }

    // 4. Non-Events streams (e.g. Open::Chat) MUST hard-reject ShareHost with Unauthorized.
    let c = as_share(&coord, &share_identity).await?;
    let (_send, mut recv) = c
        .open_stream(
            None,
            Open::Chat {
                attach_id: "a".into(),
                folder_path: "/tmp".into(),
                session_id: "s".into(),
            },
        )
        .await?;
    assert!(matches!(
        timeout(WAIT, read_frame::<Response>(&mut recv)).await??,
        Err(WireError::Unauthorized { .. })
    ));
    wait_closed(&c).await;

    // 5. Normal paired machine MUST NOT be allowed to call SharePublishersSync.
    let normal = coord.paired_client().await?;
    let res = normal.share_publishers_sync().await;
    assert!(
        matches!(res, Err(ClientError::Wire(WireError::Unauthorized { .. }))),
        "expected Unauthorized for normal client calling SharePublishersSync, got {res:?}"
    );

    member.handle.shutdown().await;
    coord.handle.shutdown().await;
    share.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_share_host_over_pinned_relay_without_fleet_relays() -> Result<()> {
    let (pinned, _relay_server) = relay(Ipv4Addr::LOCALHOST).await?;

    let share_tmp = tempfile::tempdir()?;
    let mut share_cfg = ShareConfig::default();
    share_cfg.base_domain = "relay-share.example.test".into();
    share_cfg.listen = "127.0.0.1:0".parse()?;
    share_cfg.http_listen = "127.0.0.1:0".parse()?;
    share_cfg.relays = vec![RelayConfig {
        url: pinned.url.clone(),
        pin: pinned.pin.clone(),
        token: None,
        token_file: None,
        quic_port: pinned.quic_port,
    }];
    let share = axome_share::start_daemon(ShareDirs::under(share_tmp.path()), share_cfg).await?;

    let server = start_server(false).await?;
    let local = server.local_client().await?;
    assert!(local.server_config_get().await?.relays.is_empty());

    // Wait for share daemon to connect to the pinned relay.
    timeout(Duration::from_secs(10), async {
        while !share
            .endpoint()
            .home_relay_status()
            .get()
            .iter()
            .any(|s| s.is_connected())
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;

    // Invalid token over pinned relay must fail cleanly and leave fleet relays empty.
    let mut bad_link = share
        .create_pair_link(None)?
        .parse::<PairLink>()
        .map_err(anyhow::Error::msg)?;
    bad_link.addresses.clear();
    bad_link.token = "invalid-token".into();
    let bad_res = local
        .share_host_pair(bad_link.to_string(), "RelayShare".into(), false)
        .await;
    assert!(
        matches!(
            bad_res,
            Err(ClientError::Wire(WireError::InvalidArgument { .. }))
        ),
        "expected InvalidArgument for invalid token, got {bad_res:?}"
    );
    assert!(local.share_hosts_list().await?.is_empty());
    assert!(local.server_config_get().await?.relays.is_empty());

    // Valid token with zero direct addresses pairs purely through the pinned relay
    // and never pollutes fleet home relays.
    let mut good_link = share
        .create_pair_link(None)?
        .parse::<PairLink>()
        .map_err(anyhow::Error::msg)?;
    good_link.addresses.clear();
    let host = local
        .share_host_pair(good_link.to_string(), "RelayShare".into(), false)
        .await?;
    assert_eq!(host.id, share.machine_id().to_string());
    assert!(local.server_config_get().await?.relays.is_empty());

    let status = local.share_host_test(host.id).await?;
    assert!(status.connected);

    server.handle.shutdown().await;
    share.shutdown().await;
    Ok(())
}
