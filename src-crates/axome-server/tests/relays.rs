use crate::{
    service::local_client,
    support::{relay, Daemon},
};
use anyhow::Result;
use axome_client::{RemoteClient, RemoteError};
use axome_protocol::{
    pairing::PairLink,
    rpc::{Request, WireError},
    server_config::{RelayConfig, SharedRelay},
};
use std::time::Duration;

async fn add(client: &RemoteClient, relay: &SharedRelay) -> Result<()> {
    client
        .server_config_set_relay(RelayConfig {
            url: relay.url.clone(),
            pin: relay.pin.clone(),
            token: relay.token.clone(),
            token_file: None,
            quic_port: relay.quic_port,
        })
        .await?;
    if relay.pin.is_some() {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !client.server_config_get().await?.relays[0].connected {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Ok::<_, RemoteError>(())
        })
        .await??;
    }
    Ok(())
}

async fn routed_call(relay: SharedRelay) -> Result<Result<(), RemoteError>> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let client = local_client(&a).await?;
    add(&client, &relay).await?;
    add(&local_client(&b).await?, &relay).await?;
    // Provision the pairing without ever teaching iroh the peer's direct path.
    axome_server::auth::append_authorized(b.config.path(), a.handle.id, "A")?;
    let id = b.handle.id.to_string();
    std::fs::write(
        a.config.path().join("settings.jsonc"),
        serde_json::json!({"machines":{"B":{"id":id,"addresses":[]}}}).to_string(),
    )?;
    let result = client
        .call(Some(&id), &Request::FolderHome {})
        .await
        .map(|_| ());
    a.handle.shutdown().await;
    b.handle.shutdown().await;
    Ok(result)
}

#[tokio::test]
async fn machines_with_only_a_shared_relay_connect() -> Result<()> {
    let (relay, _server) = relay().await?;
    routed_call(relay).await??;
    Ok(())
}

#[tokio::test]
async fn unpinned_self_signed_relay_is_refused() -> Result<()> {
    let (mut relay, _server) = relay().await?;
    relay.pin = None;
    assert!(matches!(
        routed_call(relay).await?,
        Err(RemoteError::Wire(WireError::HostUnavailable { .. }))
    ));
    Ok(())
}

#[tokio::test]
async fn join_link_brings_the_coordinator_relay() -> Result<()> {
    let (relay, _server) = relay().await?;
    let c = Daemon::start(Some(serde_json::json!({"coordinator": true}))).await?;
    let m = Daemon::start_private().await?;
    add(&local_client(&c).await?, &relay).await?;
    let mut link = c
        .pair_link(true)
        .await?
        .parse::<PairLink>()
        .map_err(anyhow::Error::msg)?;
    link.addresses.clear();
    let client = local_client(&m).await?;
    assert!(client.server_config_get().await?.relays.is_empty());
    let machine = client
        .machine_pair(link.to_string(), "C".into(), false)
        .await?;
    let relays = client.server_config_get().await?.relays;
    assert!(relays[0].managed);
    assert_eq!(relays[0].url, relay.url);
    client
        .call(Some(&machine.id), &Request::FolderHome {})
        .await?;
    client.membership_leave().await?;
    assert!(client.server_config_get().await?.relays.is_empty());
    m.handle.shutdown().await;
    c.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn probe_reports_an_untrusted_certificate_and_its_pin() -> Result<()> {
    let (relay, _server) = relay().await?;
    let daemon = Daemon::start_private().await?;
    let probe = local_client(&daemon)
        .await?
        .server_config_probe_relay(relay.url)
        .await?;
    assert!(!probe.trusted);
    assert_eq!(probe.pin, relay.pin);
    daemon.handle.shutdown().await;
    Ok(())
}
