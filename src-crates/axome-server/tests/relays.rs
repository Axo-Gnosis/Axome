use crate::support::{machines_changed, open_events, relay, Daemon};
use anyhow::Result;
use axome_client::{Client, ClientError};
use axome_protocol::{
    pairing::PairLink,
    rpc::{Request, WireError},
    server_config::{RelayConfig, SharedRelay},
};
use std::{net::Ipv4Addr, time::Duration};

/// `connect` waits until a relay connects: iroh keeps one home relay.
async fn add(client: &Client, relays: &[SharedRelay], connect: bool) -> Result<()> {
    for relay in relays {
        client
            .server_config_set_relay(RelayConfig {
                url: relay.url.clone(),
                pin: relay.pin.clone(),
                token: relay.token.clone(),
                token_file: None,
                quic_port: relay.quic_port,
            })
            .await?;
    }
    if connect {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !client
                .server_config_get()
                .await?
                .relays
                .iter()
                .any(|relay| relay.connected)
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Ok::<_, ClientError>(())
        })
        .await??;
    }
    Ok(())
}

async fn routed_call(relays: &[SharedRelay], connect: bool) -> Result<Result<(), ClientError>> {
    let a = Daemon::start(None).await?;
    let b = Daemon::start(None).await?;
    let client = a.local_client().await?;
    add(&client, relays, connect).await?;
    add(&b.local_client().await?, relays, connect).await?;
    // Provision the pairing without ever teaching iroh the peer's direct path.
    axome_server::auth::append_authorized(b.config.path(), a.handle.id, "A")?;
    let id = b.handle.id.to_string();
    let mut events = open_events(&client).await?;
    std::fs::write(
        a.config.path().join("settings.jsonc"),
        serde_json::json!({"machines":{"B":{"id":id,"addresses":[]}}}).to_string(),
    )?;
    machines_changed(&mut events).await?;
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
    let (relay, _server) = relay(Ipv4Addr::LOCALHOST).await?;
    routed_call(&[relay], true).await??;
    Ok(())
}

#[tokio::test]
async fn unpinned_self_signed_relay_is_refused() -> Result<()> {
    let (mut relay, _server) = relay(Ipv4Addr::LOCALHOST).await?;
    relay.pin = None;
    assert!(matches!(
        routed_call(&[relay], false).await?,
        Err(ClientError::Wire(WireError::HostUnavailable { .. }))
    ));
    Ok(())
}

#[tokio::test]
async fn join_link_brings_the_coordinator_relay() -> Result<()> {
    let (relay, _server) = relay(Ipv4Addr::LOCALHOST).await?;
    let c = Daemon::start(Some(serde_json::json!({"coordinator": true}))).await?;
    let m = Daemon::start_private().await?;
    add(&c.local_client().await?, &[relay.clone()], true).await?;
    let mut link = c
        .pair_link(true)
        .await?
        .parse::<PairLink>()
        .map_err(anyhow::Error::msg)?;
    link.addresses.clear();
    let client = m.local_client().await?;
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
    let (relay, _server) = relay(Ipv4Addr::LOCALHOST).await?;
    let daemon = Daemon::start_private().await?;
    let probe = daemon
        .local_client()
        .await?
        .server_config_probe_relay(relay.url)
        .await?;
    assert!(!probe.trusted);
    assert_eq!(probe.pin, relay.pin);
    daemon.handle.shutdown().await;
    Ok(())
}

/// A pin is trusted only for the relay host it was configured for. iroh uses
/// one home relay, so each relay is proven alone, with the other's pin
/// configured for a relay that is down.
#[tokio::test]
async fn relay_pins_are_scoped_to_their_host() -> Result<()> {
    let second = Ipv4Addr::new(127, 0, 0, 2);
    let (one, one_server) = relay(Ipv4Addr::LOCALHOST).await?;
    let (two, two_server) = relay(second).await?;
    let swapped = [
        SharedRelay {
            pin: two.pin.clone(),
            ..one.clone()
        },
        SharedRelay {
            pin: one.pin.clone(),
            ..two.clone()
        },
    ];
    assert!(matches!(
        routed_call(&swapped, false).await?,
        Err(ClientError::Wire(WireError::HostUnavailable { .. }))
    ));
    two_server.shutdown().await?;
    routed_call(&[one.clone(), two], true).await??;
    let (two, _two_server) = relay(second).await?;
    one_server.shutdown().await?;
    routed_call(&[one, two], true).await??;
    Ok(())
}
