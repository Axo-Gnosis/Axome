use crate::server_config::SharedRelay;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use std::{fmt, net::Ipv6Addr, str::FromStr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairKind {
    Direct,
    Join {
        relays: Vec<SharedRelay>,
    },
    Share {
        base_domain: String,
        relays: Vec<SharedRelay>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairLink {
    pub id: String,
    pub token: String,
    pub kind: PairKind,
    pub addresses: Vec<String>,
}

pub fn valid_machine_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub fn valid_domain(domain: &str) -> bool {
    if domain.is_empty() || domain.len() > 253 {
        return false;
    }
    domain.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

pub fn valid_address(address: &str) -> bool {
    let Some((host, port)) = address.rsplit_once(':') else {
        return false;
    };
    if !port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|n| n != 0) {
        return false;
    }
    if let Some(ip) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ip
            .parse::<Ipv6Addr>()
            .is_ok_and(|ip| !ip.is_unicast_link_local());
    }
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

impl fmt::Display for PairLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const ESCAPE: &percent_encoding::AsciiSet =
            &NON_ALPHANUMERIC.remove(b'.').remove(b'-').remove(b'_');
        write!(f, "axome-pair://{}/{}", self.id, self.token)?;
        let mut sep = '?';
        let relays: &[SharedRelay] = match &self.kind {
            PairKind::Direct => &[],
            PairKind::Join { relays } => {
                write!(f, "?join")?;
                sep = '&';
                relays
            }
            PairKind::Share {
                base_domain,
                relays,
            } => {
                write!(f, "?share&u={}", utf8_percent_encode(base_domain, ESCAPE))?;
                sep = '&';
                relays
            }
        };
        for address in &self.addresses {
            write!(f, "{sep}a={}", utf8_percent_encode(address, ESCAPE))?;
            sep = '&';
        }
        for relay in relays {
            let json = serde_json::to_vec(relay).map_err(|_| fmt::Error)?;
            write!(f, "&r={}", URL_SAFE_NO_PAD.encode(json))?;
        }
        Ok(())
    }
}

impl FromStr for PairLink {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let rest = value
            .strip_prefix("axome-pair://")
            .ok_or("pairing scheme must be axome-pair://")?;
        if rest.contains('#') {
            return Err("unexpected fragment".into());
        }
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (id, token) = path.split_once('/').ok_or("missing token segment")?;
        if id.len() != 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("invalid machine id".into());
        }
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("invalid token segment".into());
        }
        let mut join = false;
        let mut share = false;
        let mut base_domain: Option<String> = None;
        let mut addresses = Vec::new();
        let mut relays = Vec::new();
        for param in query.split('&').filter(|_| !query.is_empty()) {
            if param == "join" {
                join = true;
            } else if param == "share" {
                share = true;
            } else if let Some(encoded) = param.strip_prefix("u=") {
                if base_domain.is_some() {
                    return Err("duplicate base domain parameter".into());
                }
                let domain = percent_decode_str(encoded)
                    .decode_utf8()
                    .map_err(|_| "invalid base domain encoding")?;
                base_domain = Some(domain.into_owned());
            } else if let Some(encoded) = param.strip_prefix("a=") {
                let address = percent_decode_str(encoded)
                    .decode_utf8()
                    .map_err(|_| "invalid address encoding")?;
                if !valid_address(&address) {
                    return Err("invalid address: expected host:port".into());
                }
                addresses.push(address.into_owned());
            } else if let Some(encoded) = param.strip_prefix("r=") {
                let json = URL_SAFE_NO_PAD
                    .decode(encoded)
                    .map_err(|_| "invalid relay encoding")?;
                relays.push(serde_json::from_slice(&json).map_err(|_| "invalid relay JSON")?);
            } else {
                return Err("unknown pairing parameter".into());
            }
        }
        if join && share {
            return Err("cannot combine join and share".into());
        }
        if !share && base_domain.is_some() {
            return Err("base domain requires share".into());
        }
        let kind = if join {
            PairKind::Join { relays }
        } else if share {
            let base_domain = match base_domain {
                Some(domain) if valid_domain(&domain) => domain,
                Some(_) => return Err("invalid base domain".into()),
                None => return Err("share requires base domain".into()),
            };
            PairKind::Share {
                base_domain,
                relays,
            }
        } else {
            if !relays.is_empty() {
                return Err("relay requires join or share".into());
            }
            PairKind::Direct
        };
        Ok(Self {
            id: id.into(),
            token: token.into(),
            kind,
            addresses,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_link_round_trip() {
        let plain = format!("axome-pair://{}/token-_", "ab".repeat(32));
        let mut link: PairLink = plain.parse().unwrap();
        assert_eq!(link.to_string(), plain);
        link.addresses = vec!["my.host:7420".into(), "[2001:db8::10]:1".into()];
        assert_eq!(
            link.to_string(),
            format!("{plain}?a=my.host%3A7420&a=%5B2001%3Adb8%3A%3A10%5D%3A1")
        );
        assert_eq!(link.to_string().parse::<PairLink>().unwrap(), link);
        let relay = SharedRelay {
            url: "https://relay".into(),
            token: Some("secret".into()),
            pin: None,
            quic_port: Some(7842),
        };
        link.kind = PairKind::Join {
            relays: vec![relay.clone()],
        };
        assert!(link.to_string().starts_with(&format!("{plain}?join&a=")));
        assert_eq!(link.to_string().parse::<PairLink>().unwrap(), link);

        link.kind = PairKind::Direct;
        assert!(!link.to_string().contains("&r="));

        link.kind = PairKind::Share {
            base_domain: "share.example.com".into(),
            relays: vec![relay],
        };
        let encoded = link.to_string();
        assert!(encoded.starts_with(&format!("{plain}?share&u=share.example.com&a=")));
        assert!(encoded.contains("&r="));
        assert_eq!(encoded.parse::<PairLink>().unwrap(), link);
    }

    #[test]
    fn invalid_pair_links() {
        let id = "ab".repeat(32);
        let plain = format!("axome-pair://{id}/token");
        let relay = URL_SAFE_NO_PAD.encode(r#"{"url":"https://relay"}"#);
        for (value, part) in [
            (format!("axome://{id}/token"), "scheme"),
            (format!("axome-pair://{}/token", id.to_uppercase()), "id"),
            (format!("axome-pair://{id}"), "token"),
            (format!("{plain}/more"), "token"),
            (format!("{plain}#fragment"), "fragment"),
            (format!("{plain}?a=host:0"), "address"),
            (format!("{plain}?a=[fe80::1]:7420"), "address"),
            (format!("{plain}?r={relay}"), "relay"),
            (format!("{plain}?join&r=!"), "relay"),
            (format!("{plain}?join&share&u=share.example.com"), "combine"),
            (format!("{plain}?u=share.example.com"), "share"),
            (format!("{plain}?share"), "base domain"),
            (format!("{plain}?share&u="), "base domain"),
            (format!("{plain}?share&u=https%3A%2F%2Fbad"), "base domain"),
            (format!("{plain}?share&u=-bad.example"), "base domain"),
            (format!("{plain}?share&u=share.example:7425"), "base domain"),
            (format!("{plain}?extra"), "parameter"),
        ] {
            assert!(
                value.parse::<PairLink>().unwrap_err().contains(part),
                "expected '{part}' error for {value}"
            );
        }
    }
}
