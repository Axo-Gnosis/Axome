//! Validation, random slug/nonce generation, CSP, BLAKE3, and expiry helpers.

use super::invalid;
use axome_protocol::{
    rpc::WireError,
    share::{encode_base36_u128, validate_artifact_rel_path, ArtifactCsp, ArtifactExpiry},
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use ring::rand::{SecureRandom, SystemRandom};

/// Validate a canonical artifact-relative file path.
pub(super) fn normalize_artifact_path(path: &str) -> Result<String, WireError> {
    validate_artifact_rel_path(path).map_err(invalid)
}

pub fn valid_blake3(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn validate_csp(csp: &ArtifactCsp) -> Result<(), WireError> {
    if let ArtifactCsp::External {
        connect_src,
        img_src,
        script_src,
    } = csp
    {
        for source in connect_src.iter().chain(img_src).chain(script_src) {
            if !is_valid_csp_origin(source) {
                return Err(invalid(format!("invalid CSP origin: {source:?}")));
            }
        }
    }
    Ok(())
}

fn is_valid_csp_origin(source: &str) -> bool {
    if source.is_empty() {
        return false;
    }
    if !source.bytes().all(|b| {
        (0x21..=0x7e).contains(&b)
            && !matches!(b, b';' | b',' | b'\'' | b'"' | b'\\' | b'@' | b'?' | b'#')
    }) {
        return false;
    }
    let (scheme, after_scheme) = if let Some(rest) = source.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = source.strip_prefix("http://") {
        ("http", rest)
    } else {
        return false;
    };
    let (authority, path_part) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, ""),
    };
    if authority.is_empty() {
        return false;
    }
    // Permit wildcard subdomain host-sources such as `https://*.example.com`.
    let normalized_authority = match authority.strip_prefix("*.") {
        Some(rest) if !rest.is_empty() && !rest.contains('*') => rest,
        Some(_) => return false,
        None if authority.contains('*') => return false,
        None => authority,
    };
    let candidate = format!("{scheme}://{normalized_authority}{path_part}");
    let Ok(uri) = candidate.parse::<axum::http::Uri>() else {
        return false;
    };
    let Some(host) = uri.host() else {
        return false;
    };
    !host.is_empty() && uri.port_u16() != Some(0)
}

pub(super) fn generate_cookie_nonce() -> Result<String, WireError> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| WireError::Internal {
            message: "failed to generate cookie nonce".into(),
        })?;
    Ok(hex::encode(bytes))
}

/// Generate a 128-bit random lowercase base36 slug (25 chars, always valid).
pub(super) fn generate_slug() -> Result<String, WireError> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| WireError::Internal {
            message: "failed to generate random artifact slug".into(),
        })?;
    Ok(encode_base36_u128(u128::from_be_bytes(bytes)))
}

pub(super) fn expiry_to_str(expiry: ArtifactExpiry) -> &'static str {
    match expiry {
        ArtifactExpiry::Hours24 => "hours24",
        ArtifactExpiry::Days7 => "days7",
        ArtifactExpiry::Days30 => "days30",
        ArtifactExpiry::Days90 => "days90",
        ArtifactExpiry::Never => "never",
    }
}

pub(super) fn expiry_from_str(value: &str) -> Result<ArtifactExpiry, WireError> {
    match value {
        "hours24" => Ok(ArtifactExpiry::Hours24),
        "days7" => Ok(ArtifactExpiry::Days7),
        "days30" => Ok(ArtifactExpiry::Days30),
        "days90" => Ok(ArtifactExpiry::Days90),
        "never" => Ok(ArtifactExpiry::Never),
        other => Err(WireError::Database {
            message: format!("unknown artifact expiry kind: {other}"),
        }),
    }
}

pub(super) fn expiry_to_rfc3339(now: DateTime<Utc>, expiry: ArtifactExpiry) -> Option<String> {
    let duration = match expiry {
        ArtifactExpiry::Hours24 => ChronoDuration::hours(24),
        ArtifactExpiry::Days7 => ChronoDuration::days(7),
        ArtifactExpiry::Days30 => ChronoDuration::days(30),
        ArtifactExpiry::Days90 => ChronoDuration::days(90),
        ArtifactExpiry::Never => return None,
    };
    Some((now + duration).to_rfc3339())
}

pub(super) fn is_expired(expires_at: Option<&str>, now_str: &str) -> bool {
    let Some(exp) = expires_at else {
        return false;
    };
    exp <= now_str
}

pub(super) fn parse_csp(json: &str) -> Result<ArtifactCsp, WireError> {
    serde_json::from_str(json).map_err(|e| WireError::Database {
        message: format!("invalid stored CSP JSON: {e}"),
    })
}
