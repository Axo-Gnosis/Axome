//! Relay URL parsing, pinned TLS certificate verification, and leaf probing.
//!
//! Shared between `axome-server` and `axome-share`.

use crate::ClientError;
use axome_protocol::server_config::{RelayConfig, RelayProbe, SharedRelay};
use iroh::RelayUrl;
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
    collections::{HashMap, HashSet},
    fs, io,
    net::IpAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{net::TcpStream, time::timeout};

/// Default UDP port used for relay QUIC address discovery on `https://` relays.
pub const DEFAULT_QUIC_PORT: u16 = 7842;

/// A relay entry checked once, for both config files and live endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRelay {
    pub url: RelayUrl,
    pub pin: Option<[u8; 32]>,
}

impl ParsedRelay {
    /// Insert this relay's pinned TLS digest (if any) under its normalized host.
    pub fn record_pin(&self, pins: &mut HashMap<String, HashSet<[u8; 32]>>) {
        if let Some(pin) = self.pin {
            let host = self.url.host_str().map(pin_host).unwrap_or_default();
            pins.entry(host).or_default().insert(pin);
        }
    }
}

/// Validate a relay URL, optional certificate SHA-256 pin, and optional QUIC port.
pub fn parse_relay(
    url: &str,
    pin: Option<&str>,
    quic_port: Option<u16>,
) -> Result<ParsedRelay, ClientError> {
    let parsed: RelayUrl = url
        .parse()
        .map_err(|error| ClientError::transport("invalid relay URL", error))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.has_host()
        || parsed.port() == Some(0)
    {
        return Err(ClientError::Transport(
            "expected an http or https URL".into(),
        ));
    }
    if quic_port == Some(0) {
        return Err(ClientError::Transport("invalid relay quicPort".into()));
    }
    let pin = pin
        .map(|pin| {
            let hash = pin
                .split_once(':')
                .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("sha256"))
                .map_or(pin, |(_, hash)| hash)
                .replace(':', "");
            let mut digest = [0; 32];
            hex::decode_to_slice(hash, &mut digest)
                .map_err(|_| ClientError::Transport("expected a 64-hex certificate pin".into()))?;
            Ok::<_, ClientError>(digest)
        })
        .transpose()?;
    Ok(ParsedRelay { url: parsed, pin })
}

fn validate_token_source(relay: &RelayConfig) -> Result<(), ClientError> {
    if let Some(path) = &relay.token_file {
        if relay.token.is_some() {
            return Err(ClientError::Transport(
                "set either token or tokenFile, not both".into(),
            ));
        }
        if !path.is_absolute() {
            return Err(ClientError::Transport(
                "tokenFile must be an absolute path".into(),
            ));
        }
    }
    Ok(())
}

/// Validate relay entries for unique normalized URLs and valid token sources.
pub fn validate_relays(relays: &[RelayConfig]) -> Result<(), ClientError> {
    let mut urls = HashSet::new();
    for relay in relays {
        let parsed = parse_relay(&relay.url, relay.pin.as_deref(), relay.quic_port)?;
        if !urls.insert(parsed.url) {
            return Err(ClientError::Transport(format!(
                "duplicate relay URL: {}",
                relay.url
            )));
        }
        validate_token_source(relay)?;
    }
    Ok(())
}

fn read_relay_token(relay: &RelayConfig) -> Result<SharedRelay, ClientError> {
    let token = match &relay.token_file {
        Some(path) => Some(
            fs::read_to_string(path)
                .map_err(|error| {
                    ClientError::transport(format!("read relay token {}", path.display()), error)
                })?
                .trim()
                .to_owned(),
        ),
        None => relay.token.clone(),
    };
    Ok(SharedRelay {
        url: relay.url.clone(),
        token,
        pin: relay.pin.clone(),
        quic_port: relay.quic_port,
    })
}

/// Resolve a single relay config by reading `token_file` (when set) into a `SharedRelay`.
pub fn resolve_relay(relay: &RelayConfig) -> Result<SharedRelay, ClientError> {
    validate_token_source(relay)?;
    read_relay_token(relay)
}

/// Validate all relays and resolve each `token_file` into a `SharedRelay`.
pub fn resolve_relays(relays: &[RelayConfig]) -> Result<Vec<SharedRelay>, ClientError> {
    validate_relays(relays)?;
    relays.iter().map(read_relay_token).collect()
}

/// Parse a `SharedRelay` and build the corresponding `iroh_relay::RelayConfig`.
pub fn build_iroh_relay_config(
    relay: &SharedRelay,
) -> Result<(ParsedRelay, iroh_relay::RelayConfig), ClientError> {
    let parsed = parse_relay(&relay.url, relay.pin.as_deref(), relay.quic_port)?;
    let quic = (parsed.url.scheme() == "https")
        .then(|| RelayQuicConfig::new(relay.quic_port.unwrap_or(DEFAULT_QUIC_PORT)));
    let mut config = iroh_relay::RelayConfig::new(parsed.url.clone(), quic);
    if let Some(token) = &relay.token {
        config = config.with_auth_token(token.clone());
    }
    Ok((parsed, config))
}

/// Pinned certificate digests by relay host. A pin is accepted only for the
/// host it was configured for; relays sharing a host share their pins.
pub type Pins = Arc<RwLock<HashMap<String, HashSet<[u8; 32]>>>>;

/// The host a pin belongs to, spelled the same for a relay URL and a TLS name.
fn pin_host(host: &str) -> String {
    let host = host.trim_matches(['[', ']']).trim_end_matches('.');
    host.parse::<IpAddr>()
        .map_or_else(|_| host.to_ascii_lowercase(), |ip| ip.to_string())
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

impl RelayVerifier {
    fn pinned_or_public(public: Arc<WebPkiServerVerifier>, pins: Pins) -> Self {
        Self {
            public,
            policy: Trust::PinnedOrPublic(pins),
        }
    }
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

/// Build an iroh relay TLS configuration trusting either public WebPKI roots or
/// leaf certificate digests recorded in `pins`.
pub fn ca_tls_config(pins: Pins) -> CaTlsConfig {
    CaTlsConfig::custom_server_cert_verifier(Arc::new(move |provider| {
        Ok(Arc::new(RelayVerifier::pinned_or_public(
            public_verifier(provider)?,
            pins.clone(),
        )))
    }))
}

/// Inspect the HTTPS leaf certificate without sending any relay credentials.
pub async fn probe_relay(url: &str) -> Result<RelayProbe, ClientError> {
    let relay = parse_relay(url, None, None)?.url;
    if relay.scheme() == "http" {
        return Ok(RelayProbe {
            trusted: true,
            pin: None,
        });
    }
    probe_https(&relay)
        .await
        .map_err(|error| ClientError::transport("probe relay", error))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relay_urls_and_pins() {
        let hex_pin = "ab".repeat(32);
        let parsed = parse_relay("https://relay.example:8443", Some(&hex_pin), Some(7842)).unwrap();
        assert_eq!(parsed.url.host_str(), Some("relay.example"));
        assert_eq!(parsed.pin, Some([0xab; 32]));

        let prefixed = format!("sha256:{}", "cd".repeat(32));
        let parsed2 = parse_relay("https://relay.example", Some(&prefixed), None).unwrap();
        assert_eq!(parsed2.pin, Some([0xcd; 32]));

        assert!(parse_relay("ftp://relay.example", None, None).is_err());
        assert!(parse_relay("https://relay.example", None, Some(0)).is_err());
        assert!(parse_relay("https://relay.example", Some("bad"), None).is_err());
    }

    #[test]
    fn normalizes_pin_hosts() {
        assert_eq!(pin_host("Relay.Example."), "relay.example");
        assert_eq!(pin_host("[2001:db8::1]"), "2001:db8::1");
    }

    #[test]
    fn validates_and_resolves_relays() {
        let dir = tempfile::tempdir().unwrap();
        let token_path = dir.path().join("relay.token");
        fs::write(&token_path, "  secret-tok \n").unwrap();

        let cfg = RelayConfig {
            url: "https://relay.example".into(),
            token: None,
            token_file: Some(token_path),
            pin: None,
            quic_port: None,
        };
        let resolved = resolve_relays(&[cfg.clone()]).unwrap();
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].token.as_deref(), Some("secret-tok"));

        let (parsed, iroh_cfg) = build_iroh_relay_config(&resolved[0]).unwrap();
        assert_eq!(parsed.url.host_str(), Some("relay.example"));
        assert!(iroh_cfg.quic.is_some());

        // Duplicate normalized URL
        let dup = RelayConfig {
            url: "https://relay.example/".into(),
            token: None,
            token_file: None,
            pin: None,
            quic_port: None,
        };
        assert!(validate_relays(&[cfg.clone(), dup]).is_err());

        // Mutual exclusion of token & token_file
        let both = RelayConfig {
            token: Some("inline".into()),
            ..cfg.clone()
        };
        assert!(validate_relays(&[both]).is_err());

        // Relative token_file rejected
        let relative = RelayConfig {
            token_file: Some("rel.token".into()),
            ..cfg
        };
        assert!(validate_relays(&[relative]).is_err());
    }
}
