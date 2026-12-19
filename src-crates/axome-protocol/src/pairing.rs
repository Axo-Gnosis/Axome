use crate::server_config::SharedRelay;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use std::{fmt, net::Ipv6Addr, str::FromStr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairLink {
    pub id: String,
    pub token: String,
    pub join: bool,
    pub addresses: Vec<String>,
    pub relays: Vec<SharedRelay>,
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
        write!(f, "axome-pair://{}/{}", self.id, self.token)?;
        let mut sep = '?';
        if self.join {
            write!(f, "?join")?;
            sep = '&';
        }
        for address in &self.addresses {
            const ESCAPE: &percent_encoding::AsciiSet =
                &NON_ALPHANUMERIC.remove(b'.').remove(b'-').remove(b'_');
            write!(f, "{sep}a={}", utf8_percent_encode(address, ESCAPE))?;
            sep = '&';
        }
        if self.join {
            for relay in &self.relays {
                let json = serde_json::to_vec(relay).map_err(|_| fmt::Error)?;
                write!(f, "&r={}", URL_SAFE_NO_PAD.encode(json))?;
            }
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
        let mut link = Self {
            id: id.into(),
            token: token.into(),
            join: false,
            addresses: Vec::new(),
            relays: Vec::new(),
        };
        for param in query.split('&').filter(|_| !query.is_empty()) {
            if param == "join" {
                link.join = true;
            } else if let Some(encoded) = param.strip_prefix("a=") {
                let address = percent_decode_str(encoded)
                    .decode_utf8()
                    .map_err(|_| "invalid address encoding")?;
                if !valid_address(&address) {
                    return Err("invalid address: expected host:port".into());
                }
                link.addresses.push(address.into_owned());
            } else if let Some(encoded) = param.strip_prefix("r=") {
                let json = URL_SAFE_NO_PAD
                    .decode(encoded)
                    .map_err(|_| "invalid relay encoding")?;
                link.relays
                    .push(serde_json::from_slice(&json).map_err(|_| "invalid relay JSON")?);
            } else {
                return Err("unknown pairing parameter".into());
            }
        }
        if !link.join && !link.relays.is_empty() {
            return Err("relay requires join".into());
        }
        Ok(link)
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
        link.join = true;
        link.relays.push(SharedRelay {
            url: "https://relay".into(),
            token: Some("secret".into()),
            pin: None,
            quic_port: Some(7842),
        });
        assert!(link.to_string().starts_with(&format!("{plain}?join&a=")));
        assert_eq!(link.to_string().parse::<PairLink>().unwrap(), link);
        link.join = false;
        assert!(!link.to_string().contains("&r="));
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
            (format!("{plain}?extra"), "parameter"),
        ] {
            assert!(value.parse::<PairLink>().unwrap_err().contains(part));
        }
    }
}
