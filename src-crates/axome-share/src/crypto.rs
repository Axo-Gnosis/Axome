//! Unlock cookie HMAC signing and Argon2id password hashing helpers.

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axome_client::peer_auth::atomic_write_private;
use axome_protocol::rpc::WireError;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{fs, io, path::Path};

const COOKIE_KEY_FILE: &str = "cookie.key";

/// Signs and verifies HTTP unlock cookies using a prebuilt HMAC-SHA256 key
/// loaded from `<data_dir>/cookie.key`.
#[derive(Clone)]
pub struct CookieSigner {
    key: hmac::Key,
}

impl CookieSigner {
    /// Load `<data_dir>/cookie.key`, generating a fresh 32-byte key on first start.
    pub fn load_or_create(data_dir: &Path) -> anyhow::Result<Self> {
        let bytes = load_or_create_cookie_key(data_dir)?;
        Ok(Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, &bytes),
        })
    }

    /// Sign an unlock cookie binding `(exp_unix, cookie_nonce, password_version, artifact_id)`.
    pub fn sign_unlock_cookie(
        &self,
        artifact_id: &str,
        cookie_nonce: &str,
        password_version: i64,
        ttl_secs: i64,
    ) -> String {
        let exp_unix = Utc::now().timestamp() + ttl_secs;
        let payload = format!("{exp_unix}.{cookie_nonce}.{password_version}.{artifact_id}");
        let sig = hmac::sign(&self.key, payload.as_bytes());
        format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(payload.as_bytes()),
            URL_SAFE_NO_PAD.encode(sig.as_ref())
        )
    }

    /// Verify an HMAC-signed unlock cookie against the current `(artifact_id, cookie_nonce, password_version)`.
    pub fn verify_unlock_cookie(
        &self,
        token: &str,
        artifact_id: &str,
        cookie_nonce: &str,
        password_version: i64,
    ) -> bool {
        let Some((payload_b64, sig_b64)) = token.split_once('.') else {
            return false;
        };
        let (Ok(payload_bytes), Ok(sig_bytes)) = (
            URL_SAFE_NO_PAD.decode(payload_b64),
            URL_SAFE_NO_PAD.decode(sig_b64),
        ) else {
            return false;
        };
        if hmac::verify(&self.key, &payload_bytes, &sig_bytes).is_err() {
            return false;
        }
        let Ok(payload) = std::str::from_utf8(&payload_bytes) else {
            return false;
        };
        let mut parts = payload.splitn(4, '.');
        let (Some(exp_s), Some(nonce), Some(ver_s), Some(id)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let (Ok(exp_unix), Ok(ver)) = (exp_s.parse::<i64>(), ver_s.parse::<i64>()) else {
            return false;
        };
        exp_unix > Utc::now().timestamp()
            && nonce == cookie_nonce
            && ver == password_version
            && id == artifact_id
    }
}

fn load_or_create_cookie_key(data_dir: &Path) -> anyhow::Result<[u8; 32]> {
    let path = data_dir.join(COOKIE_KEY_FILE);
    match fs::read(&path) {
        Ok(bytes) => {
            let key: [u8; 32] = bytes
                .try_into()
                .map_err(|_| anyhow::anyhow!("{} must be exactly 32 bytes", path.display()))?;
            Ok(key)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(data_dir)?;
            let mut key = [0u8; 32];
            SystemRandom::new()
                .fill(&mut key)
                .map_err(|_| anyhow::anyhow!("failed to generate cookie signing key"))?;
            atomic_write_private(data_dir, COOKIE_KEY_FILE, &key, true)?;
            Ok(key)
        }
        Err(error) => Err(error.into()),
    }
}

/// Hash a password with Argon2id using `ring::rand::SystemRandom`.
pub fn hash_password(password: &str) -> Result<String, WireError> {
    let mut salt_bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut salt_bytes)
        .map_err(|_| WireError::Internal {
            message: "failed to generate password salt".into(),
        })?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|e| WireError::Internal {
        message: format!("failed to encode salt: {e}"),
    })?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| WireError::Internal {
            message: format!("failed to hash password: {e}"),
        })
}

/// Verify a plaintext password against a stored Argon2id PHC string.
pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}
