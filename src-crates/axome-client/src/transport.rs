use crate::{ClientError, Identity};
use axome_protocol::rpc::{ALPN, MAX_STREAMS_PER_CONNECTION};
pub use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::{
    endpoint::{presets, Builder, IdleTimeout, PortmapperConfig, QuicTransportConfig},
    RelayMode,
};
pub use iroh::{Endpoint, EndpointAddr};
use std::{
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

/// Requests carry no deadline of their own: a call ends when its reply arrives
/// or the connection closes. Keep-alives hold a live connection open, and a
/// peer that stops answering is dropped after this long, failing its calls.
/// iroh 1.7's defaults; pinned because that guarantee is ours.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const KEEP_ALIVE: Duration = Duration::from_secs(5);

/// The endpoint every Axome node starts from: its identity, stream limits and
/// idle timeout. `accept` admits incoming Axome connections.
pub fn builder(identity: &Identity, accept: bool) -> Builder {
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(MAX_STREAMS_PER_CONNECTION.into())
        .max_concurrent_uni_streams(0u32.into())
        .keep_alive_interval(KEEP_ALIVE)
        .max_idle_timeout(Some(
            IdleTimeout::try_from(IDLE_TIMEOUT).expect("idle timeout fits a QUIC varint"),
        ))
        .build();
    let builder = Endpoint::builder(presets::Minimal)
        .secret_key(identity.secret())
        .transport_config(transport);
    if accept {
        builder.alpns(vec![ALPN.to_vec()])
    } else {
        builder
    }
}

/// A private endpoint on 127.0.0.1, without relays or port mapping.
pub async fn loopback_endpoint(identity: &Identity, accept: bool) -> Result<Endpoint, ClientError> {
    builder(identity, accept)
        .relay_mode(RelayMode::Disabled)
        .portmapper_config(PortmapperConfig::Disabled)
        .clear_ip_transports()
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .map_err(|error| ClientError::transport("configure loopback address", error))?
        .bind()
        .await
        .map_err(|error| ClientError::transport("bind loopback endpoint", format!("{error:#}")))
}
