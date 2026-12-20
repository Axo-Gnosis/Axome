//! The service's iroh endpoint for other machines: relays, relay certificate
//! trust, and the relay probe.

use anyhow::{anyhow, ensure, Context};
use axome_client::{
    transport::{builder, Endpoint, EndpointAddr},
    ClientError, Identity, MachineId,
};
use axome_protocol::server_config::{RelayProbe, SharedRelay};
use futures_util::future::join_all;
use iroh::{
    endpoint::{BindError, PortmapperConfig},
    RelayConfig, RelayMap, RelayMode, RelayUrl, TransportAddr, Watcher,
};
use iroh_relay::{tls::CaTlsConfig, RelayQuicConfig};
use parking_lot::RwLock;
use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        WebPkiServerVerifier,
    },
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    net::{IpAddr, SocketAddr},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    net::{lookup_host, TcpStream},
    sync::Mutex,
    time::{sleep, timeout, Instant},
};

const DEFAULT_QUIC_PORT: u16 = 7842;

/// A relay entry checked once, for both the config file and the live endpoint.
pub(crate) struct ParsedRelay {
    pub url: RelayUrl,
    pub pin: Option<[u8; 32]>,
}

/// Both `RelayConfig` (before its token file is read) and `SharedRelay` go
/// through here, so it takes the fields they share.
pub(crate) fn parse_relay(
    url: &str,
    pin: Option<&str>,
    quic_port: Option<u16>,
) -> anyhow::Result<ParsedRelay> {
    let parsed: RelayUrl = url.parse().context("invalid relay URL")?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https")
            && parsed.has_host()
            && parsed.port() != Some(0),
        "expected an http or https URL"
    );
    ensure!(quic_port != Some(0), "invalid relay quicPort");
    let pin = pin
        .map(|pin| {
            let hash = pin
                .split_once(':')
                .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("sha256"))
                .map_or(pin, |(_, hash)| hash)
                .replace(':', "");
            let mut digest = [0; 32];
            hex::decode_to_slice(hash, &mut digest)
                .map_err(|_| anyhow!("expected a 64-hex certificate pin"))?;
            Ok::<_, anyhow::Error>(digest)
        })
        .transpose()?;
    Ok(ParsedRelay { url: parsed, pin })
}

/// Pinned certificate digests by relay host. A pin is accepted only for the
/// host it was configured for; relays sharing a host share their pins.
type Pins = Arc<RwLock<HashMap<String, HashSet<[u8; 32]>>>>;

/// The host a pin belongs to, spelled the same for a relay URL and a TLS name.
fn pin_host(host: &str) -> String {
    let host = host.trim_matches(['[', ']']).trim_end_matches('.');
    host.parse::<IpAddr>()
        .map_or_else(|_| host.to_ascii_lowercase(), |ip| ip.to_string())
}

pub struct NetworkOptions {
    pub listen: Option<SocketAddr>,
    pub port_mapping: bool,
}

/// The endpoint a service uses for other machines.
pub struct Network {
    endpoint: Endpoint,
    pins: Pins,
    relays: RwLock<BTreeMap<RelayUrl, SharedRelay>>,
    relay_edit: Mutex<()>,
}

impl Network {
    /// A port the previous endpoint just released may still be held for a
    /// moment, so a bind that finds it in use retries briefly.
    pub async fn bind(identity: &Identity, options: NetworkOptions) -> Result<Self, ClientError> {
        let pins = Pins::default();
        let until = Instant::now() + Duration::from_secs(2);
        let endpoint = loop {
            match Self::bind_once(identity, &options, &pins).await? {
                Ok(endpoint) => break endpoint,
                Err(BindError::Sockets { source, .. })
                    if source.kind() == io::ErrorKind::AddrInUse && Instant::now() < until =>
                {
                    sleep(Duration::from_millis(100)).await
                }
                Err(error) => {
                    return Err(ClientError::Transport(format!(
                        "bind network endpoint: {error:#}"
                    )))
                }
            }
        };
        Ok(Self {
            endpoint,
            pins,
            relays: RwLock::default(),
            relay_edit: Mutex::new(()),
        })
    }

    async fn bind_once(
        identity: &Identity,
        options: &NetworkOptions,
        pins: &Pins,
    ) -> Result<Result<Endpoint, BindError>, ClientError> {
        let trusted = pins.clone();
        let tls = CaTlsConfig::custom_server_cert_verifier(Arc::new(move |provider| {
            Ok(Arc::new(RelayVerifier {
                public: public_verifier(provider)?,
                policy: Trust::PinnedOrPublic(trusted.clone()),
            }))
        }));
        let mut builder = builder(identity, options.listen.is_some())
            .relay_mode(RelayMode::Custom(RelayMap::empty()))
            .portmapper_config(if options.port_mapping {
                PortmapperConfig::default()
            } else {
                PortmapperConfig::Disabled
            })
            .ca_tls_config(tls);
        if let Some(addr) = options.listen {
            if !addr.ip().is_unspecified() {
                builder = builder.clear_ip_transports();
            }
            builder = builder.bind_addr(addr).map_err(|error| {
                ClientError::Transport(format!("configure listen address: {error}"))
            })?;
        }
        Ok(builder.bind().await)
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Validate the whole replacement before changing any live relay or certificate trust.
    pub async fn set_relays(&self, relays: &[SharedRelay]) -> Result<(), ClientError> {
        let mut next = BTreeMap::new();
        let mut pins = HashMap::<_, HashSet<_>>::new();
        for relay in relays {
            let relay_error = |error: anyhow::Error| {
                ClientError::Transport(format!("relay {}: {error:#}", relay.url))
            };
            let parsed = parse_relay(&relay.url, relay.pin.as_deref(), relay.quic_port)
                .map_err(relay_error)?;
            if let Some(pin) = parsed.pin {
                let host = parsed.url.host_str().map(pin_host).unwrap_or_default();
                pins.entry(host).or_default().insert(pin);
            }
            if next.insert(parsed.url, relay.clone()).is_some() {
                return Err(relay_error(anyhow!("duplicate URL")));
            }
        }
        let _edit = self.relay_edit.lock().await;
        *self.pins.write() = pins;
        let old = std::mem::replace(&mut *self.relays.write(), next.clone());
        for (url, relay) in &next {
            if old.get(url) == Some(relay) {
                continue;
            }
            let quic = (url.scheme() == "https")
                .then(|| RelayQuicConfig::new(relay.quic_port.unwrap_or(DEFAULT_QUIC_PORT)));
            let mut config = RelayConfig::new(url.clone(), quic);
            if let Some(token) = &relay.token {
                config = config.with_auth_token(token.clone());
            }
            self.endpoint
                .insert_relay(url.clone(), Arc::new(config))
                .await;
        }
        for url in old.keys().filter(|url| !next.contains_key(*url)) {
            self.endpoint.remove_relay(url).await;
        }
        Ok(())
    }
    pub fn home_relays(&self) -> Vec<(String, bool, Option<String>)> {
        let relays = self.relays.read();
        self.endpoint
            .home_relay_status()
            .get()
            .into_iter()
            .map(|status| {
                // iroh normalizes URLs (including appending '/'); report the configured spelling.
                let url = relays
                    .get(status.url())
                    .map_or_else(|| status.url().to_string(), |relay| relay.url.clone());
                (
                    url,
                    status.is_connected(),
                    status.last_error().map(ToString::to_string),
                )
            })
            .collect()
    }

    pub async fn relay_status_changed(&self) {
        let mut status = self.endpoint.home_relay_status();
        status.get();
        let _ = status.updated().await;
    }

    pub fn direct_addresses(&self) -> Vec<String> {
        let mut addresses: Vec<_> = self
            .endpoint
            .addr()
            .ip_addrs()
            .filter(|addr| {
                !addr.ip().is_unspecified()
                    && !matches!(addr.ip(), IpAddr::V6(ip) if ip.is_unicast_link_local())
            })
            .map(ToString::to_string)
            .collect();
        addresses.sort();
        addresses.dedup();
        addresses
    }

    pub async fn addresses_changed(&self) {
        let mut addresses = self.endpoint.watch_addr();
        addresses.get();
        let _ = addresses.updated().await;
    }

    pub async fn address_of(&self, id: MachineId, hints: &[String]) -> EndpointAddr {
        let resolved = join_all(hints.iter().map(|hint| async move {
            timeout(Duration::from_secs(3), lookup_host(hint))
                .await
                .ok()?
                .ok()
        }))
        .await;
        let ips = resolved
            .into_iter()
            .flatten()
            .flatten()
            .map(TransportAddr::Ip);
        let relays = self.relays.read();
        EndpointAddr::from_parts(
            id,
            relays.keys().cloned().map(TransportAddr::Relay).chain(ips),
        )
    }
}

fn public_verifier(provider: Arc<CryptoProvider>) -> io::Result<Arc<WebPkiServerVerifier>> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
        .build()
        .map_err(io::Error::other)
}

#[derive(Debug)]
enum Trust {
    PinnedOrPublic(Pins),
    Probe(OnceLock<RelayProbe>),
}

#[derive(Debug)]
struct RelayVerifier {
    public: Arc<WebPkiServerVerifier>,
    policy: Trust,
}

impl ServerCertVerifier for RelayVerifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest: [u8; 32] = Sha256::digest(leaf.as_ref()).into();
        let verify = || self.public.verify_server_cert(leaf, chain, name, ocsp, now);
        match &self.policy {
            Trust::PinnedOrPublic(pins) => {
                let host = pin_host(&name.to_str());
                if !pins
                    .read()
                    .get(&host)
                    .is_some_and(|pins| pins.contains(&digest))
                {
                    return verify();
                }
            }
            Trust::Probe(result) => {
                let _ = result.set(RelayProbe {
                    trusted: verify().is_ok(),
                    pin: Some(hex::encode(digest)),
                });
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.public.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.public.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.public.supported_verify_schemes()
    }
}

/// Inspect the HTTPS leaf certificate without sending any relay credentials.
pub(crate) async fn probe_relay(url: &str) -> anyhow::Result<RelayProbe> {
    let relay = parse_relay(url, None, None)?.url;
    if relay.scheme() == "http" {
        return Ok(RelayProbe {
            trusted: true,
            pin: None,
        });
    }
    Ok(probe_https(&relay).await?)
}

async fn probe_https(url: &RelayUrl) -> io::Result<RelayProbe> {
    const TIMEOUT: Duration = Duration::from_secs(5);
    let host = url
        .host_str()
        .ok_or_else(|| io::Error::other("missing host"))?
        .trim_matches(['[', ']']);
    let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(RelayVerifier {
        public: public_verifier(provider.clone())?,
        policy: Trust::Probe(OnceLock::new()),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let tcp = timeout(
        TIMEOUT,
        TcpStream::connect((host, url.port().unwrap_or(443))),
    )
    .await??;
    timeout(TIMEOUT, connector.connect(name, tcp)).await??;
    let Trust::Probe(result) = &verifier.policy else {
        unreachable!()
    };
    result
        .get()
        .cloned()
        .ok_or_else(|| io::Error::other("no relay certificate"))
}
