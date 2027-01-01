//! Shared wire types and protocol constants for `axome-share` hosts and published artifacts.

use crate::{machines::MachineRoute, rpc::WireError, server_config::SharedRelay};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const SHARE_ALPN: &[u8] = b"axome-share/1";
pub const DEFAULT_SHARE_IROH_PORT: u16 = 7424;
pub const DEFAULT_SHARE_HTTP_PORT: u16 = 7425;
pub const DEFAULT_MAX_ARTIFACT_BYTES: u64 = 25 * 1024 * 1024;
pub const DEFAULT_MAX_FILES_PER_ARTIFACT: u32 = 500;
pub const RESERVED_UNLOCK_SEGMENT: &str = "__axome_unlock";
pub const UNLOCK_PATH: &str = "/__axome_unlock";

pub const RESERVED_ARTIFACT_SLUGS: &[&str] = &[
    "www",
    "api",
    "admin",
    "share",
    "mail",
    "ns1",
    "ns2",
    "localhost",
    "assets",
    "static",
];

/// Validate a custom artifact subdomain slug.
///
/// Must be 3..=63 characters of lowercase ASCII `[a-z0-9-]`, with no leading or
/// trailing `-`, and must not match a reserved label.
pub fn valid_artifact_slug(slug: &str) -> Result<(), String> {
    if !(3..=63).contains(&slug.len()) {
        return Err("slug must be between 3 and 63 characters".into());
    }
    if slug.starts_with('-') || slug.ends_with('-') {
        return Err("slug must not start or end with '-'".into());
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("slug may only contain lowercase letters, digits, and '-'".into());
    }
    if RESERVED_ARTIFACT_SLUGS.contains(&slug) {
        return Err(format!("slug '{slug}' is reserved"));
    }
    Ok(())
}

/// Validate a relative artifact file path (from a source, bundle, or `artifact://` URL).
///
/// Rejects empty paths, NUL bytes, backslashes, control characters, leading `/`,
/// empty/`.`/`..` segments, and any segment equal to [`RESERVED_UNLOCK_SEGMENT`].
/// Returns the canonical slash-joined relative path.
pub fn validate_artifact_rel_path(path: &str) -> Result<String, String> {
    if path.is_empty()
        || path.contains('\0')
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.starts_with('/')
    {
        return Err(format!("invalid artifact path: {path}"));
    }
    let mut segments = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(format!("invalid artifact path: {path}"));
        }
        if seg == RESERVED_UNLOCK_SEGMENT {
            return Err(format!(
                "reserved artifact path segment '{RESERVED_UNLOCK_SEGMENT}' is not allowed"
            ));
        }
        segments.push(seg);
    }
    Ok(segments.join("/"))
}

/// Encode a `u128` as a fixed 25-character lowercase base36 string.
pub fn encode_base36_u128(mut value: u128) -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut chars = [b'0'; 25];
    for slot in chars.iter_mut().rev() {
        *slot = ALPHABET[(value % 36) as usize];
        value /= 36;
    }
    String::from_utf8(chars.to_vec()).expect("base36 bytes are ASCII")
}

/// Format a byte count using binary units (`B`, `KiB`, `MiB`, `GiB`).
pub fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShareHostSource {
    Direct,
    Coordinator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareHostLimits {
    pub max_artifact_bytes: u64,
    pub max_files_per_artifact: u32,
    pub max_total_bytes: u64,
    /// `Some(0)` = overwrite only, `Some(n)` = keep last `n`, `None` = unlimited.
    pub max_versions_per_artifact: Option<u32>,
    pub allow_never_expire: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareHost {
    pub id: String,
    pub name: String,
    pub base_domain: String,
    pub addresses: Vec<String>,
    pub source: ShareHostSource,
    pub is_default: bool,
    #[serde(default)]
    pub declared: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareHostStatus {
    pub id: String,
    pub connected: bool,
    pub route: Option<MachineRoute>,
    pub error: Option<String>,
    pub active_artifacts: u32,
    pub used_bytes: u64,
    pub limits: Option<ShareHostLimits>,
}

/// Share host metadata distributed in `MemberList.share_hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedShareHost {
    pub id: String,
    pub name: String,
    pub base_domain: String,
    pub addresses: Vec<String>,
    #[serde(default)]
    pub relays: Vec<SharedRelay>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ArtifactCsp {
    SelfContained,
    External {
        #[serde(default)]
        connect_src: Vec<String>,
        #[serde(default)]
        img_src: Vec<String>,
        #[serde(default)]
        script_src: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactExpiry {
    Hours24,
    Days7,
    #[default]
    Days30,
    Days90,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactFileEntry {
    pub path: String,
    pub blake3: String,
    pub size: u64,
    pub content_type: String,
    pub is_entry: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactVersionInfo {
    pub version: u32,
    pub note: Option<String>,
    pub total_bytes: u64,
    pub delta_bytes: u64,
    pub file_count: u32,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSummary {
    pub host_id: String,
    pub id: String,
    pub title: String,
    pub url: String,
    pub custom_slug: bool,
    pub csp: ArtifactCsp,
    pub expiry: ArtifactExpiry,
    pub password_protected: bool,
    pub active_version: u32,
    pub total_bytes: u64,
    pub file_count: u32,
    pub project: Option<String>,
    pub publisher_machine: String,
    pub source_session_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDetail {
    pub summary: ArtifactSummary,
    pub spa_fallback: bool,
    pub files: Vec<ArtifactFileEntry>,
    pub versions: Vec<ArtifactVersionInfo>,
    pub retention_limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactAuditSeverity {
    Warning,
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactAuditFinding {
    pub severity: ArtifactAuditSeverity,
    pub kind: String,
    pub path: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactAuditReport {
    pub findings: Vec<ArtifactAuditFinding>,
    pub scrubbed_paths: u32,
    pub has_escalation: bool,
    pub escalation_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatArtifactApproval {
    pub call_id: String,
    pub host_id: String,
    pub host_name: String,
    pub base_domain: String,
    pub existing_id: Option<String>,
    pub next_version: u32,
    pub title: String,
    pub suggested_random_id: String,
    pub default_expiry: ArtifactExpiry,
    pub csp: ArtifactCsp,
    pub spa_fallback: bool,
    pub files: Vec<ArtifactFileEntry>,
    pub total_bytes: u64,
    pub audit: ArtifactAuditReport,
    pub allow_auto_approve: bool,
    pub auto_approve_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactApproveInput {
    pub custom_slug: Option<String>,
    pub expiry: ArtifactExpiry,
    pub password: Option<String>,
    pub auto_approve: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatArtifactPublishResult {
    pub status: String,
    pub host_id: String,
    pub id: Option<String>,
    pub url: Option<String>,
    pub version: Option<u32>,
    pub title: String,
    pub total_bytes: u64,
    pub delta_bytes: u64,
    pub file_count: u32,
    pub auto_approved: bool,
    pub auto_approve_enabled: bool,
    pub password_protected: bool,
    pub csp: ArtifactCsp,
    pub expires_at: Option<String>,
    pub decline_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorMirrorSpec {
    pub id: String,
    pub addresses: Vec<String>,
    pub relays: Vec<SharedRelay>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishUploadPlan {
    pub upload_id: String,
    pub missing_hashes: Vec<String>,
    pub max_artifact_bytes: u64,
}

/// Control request sent over QUIC ALPN `b"axome-share/1"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ShareControlRequest {
    Pair {
        token: String,
        name: String,
        coordinator: Option<CoordinatorMirrorSpec>,
    },
    Status,
    List,
    Inspect {
        id: String,
    },
    ReadFile {
        id: String,
        path: String,
    },
    PullBundle {
        id: String,
    },
    PublishBegin {
        existing_id: Option<String>,
        custom_slug: Option<String>,
        title: String,
        note: Option<String>,
        csp: ArtifactCsp,
        spa_fallback: bool,
        expiry: Option<ArtifactExpiry>,
        password: Option<String>,
        project: Option<String>,
        publisher_machine: String,
        source_session_id: Option<String>,
        files: Vec<ArtifactFileEntry>,
    },
    /// Followed immediately on the same QUIC stream by one `RAW_TAG` frame carrying `size` bytes.
    UploadBlob {
        upload_id: String,
        blake3: String,
        size: u64,
    },
    PublishCommit {
        upload_id: String,
    },
    UpdateMetadata {
        id: String,
        title: Option<String>,
        new_slug: Option<String>,
        expiry: Option<ArtifactExpiry>,
        lock_csp_self_contained: bool,
    },
    SetPassword {
        id: String,
        password: Option<String>,
    },
    SetActiveVersion {
        id: String,
        version: u32,
    },
    DropVersion {
        id: String,
        version: u32,
    },
    Revoke {
        id: String,
    },
    RevokeAll,
}

/// Control reply returned over QUIC ALPN `b"axome-share/1"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "camelCase")]
pub enum ShareControlReply {
    Paired,
    Status(ShareHostStatus),
    List(Vec<ArtifactSummary>),
    Artifact(ArtifactDetail),
    /// Followed immediately on the same QUIC stream by one `RAW_TAG` frame carrying `file.size` bytes.
    File {
        file: ArtifactFileEntry,
    },
    /// Followed immediately on the same QUIC stream by one `RAW_TAG` frame per entry in manifest order.
    Bundle {
        files: Vec<ArtifactFileEntry>,
    },
    PublishPlan(PublishUploadPlan),
    BlobUploaded,
    Revoked,
    RevokedAll(u32),
    Error(WireError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_artifact_slugs() {
        for ok in ["abc", "my-app-2", "123", &"a".repeat(63)] {
            assert_eq!(valid_artifact_slug(ok), Ok(()), "expected valid: {ok}");
        }
        for bad in [
            "",
            "ab",
            &"a".repeat(64),
            "-abc",
            "abc-",
            "My-App",
            "my_app",
            "my.app",
            "a b",
        ] {
            assert!(valid_artifact_slug(bad).is_err(), "expected invalid: {bad}");
        }
        for reserved in RESERVED_ARTIFACT_SLUGS {
            assert!(
                valid_artifact_slug(reserved).is_err(),
                "expected reserved rejected: {reserved}"
            );
        }
    }

    #[test]
    fn validates_artifact_rel_paths_and_helpers() {
        assert_eq!(
            validate_artifact_rel_path("index.html").unwrap(),
            "index.html"
        );
        assert_eq!(
            validate_artifact_rel_path("assets/app.js").unwrap(),
            "assets/app.js"
        );
        for bad in [
            "",
            "/index.html",
            "assets/",
            "assets//app.js",
            ".",
            "..",
            "./index.html",
            "assets/../secret",
            "assets\\app.js",
            "bad\0path",
            "bad\npath",
            RESERVED_UNLOCK_SEGMENT,
            "__axome_unlock/login",
            "sub/__axome_unlock/x",
        ] {
            assert!(
                validate_artifact_rel_path(bad).is_err(),
                "expected invalid: {bad:?}"
            );
        }

        let slug = encode_base36_u128(0);
        assert_eq!(slug.len(), 25);
        assert_eq!(slug, "0".repeat(25));
        let max_slug = encode_base36_u128(u128::MAX);
        assert_eq!(max_slug.len(), 25);
        assert_eq!(valid_artifact_slug(&max_slug), Ok(()));

        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.0 GiB");
    }

    #[test]
    fn share_wire_models_round_trip() {
        let reqs = vec![
            ShareControlRequest::Pair {
                token: "tok".into(),
                name: "dev".into(),
                coordinator: Some(CoordinatorMirrorSpec {
                    id: "ab".repeat(32),
                    addresses: vec!["127.0.0.1:7420".into()],
                    relays: vec![SharedRelay {
                        url: "https://relay.example".into(),
                        token: Some("secret".into()),
                        pin: None,
                        quic_port: Some(7842),
                    }],
                }),
            },
            ShareControlRequest::Status,
            ShareControlRequest::List,
            ShareControlRequest::Inspect { id: "demo".into() },
            ShareControlRequest::ReadFile {
                id: "demo".into(),
                path: "index.html".into(),
            },
            ShareControlRequest::PullBundle { id: "demo".into() },
            ShareControlRequest::PublishBegin {
                existing_id: None,
                custom_slug: Some("my-demo".into()),
                title: "Demo".into(),
                note: Some("v1".into()),
                csp: ArtifactCsp::External {
                    connect_src: vec!["https://api.example".into()],
                    img_src: vec![],
                    script_src: vec![],
                },
                spa_fallback: true,
                expiry: Some(ArtifactExpiry::Days30),
                password: None,
                project: Some("axome".into()),
                publisher_machine: "workstation".into(),
                source_session_id: Some("sess-1".into()),
                files: vec![ArtifactFileEntry {
                    path: "index.html".into(),
                    blake3: "deadbeef".into(),
                    size: 12,
                    content_type: "text/html".into(),
                    is_entry: true,
                }],
            },
            ShareControlRequest::UploadBlob {
                upload_id: "u1".into(),
                blake3: "deadbeef".into(),
                size: 4,
            },
            ShareControlRequest::PublishCommit {
                upload_id: "u1".into(),
            },
            ShareControlRequest::UpdateMetadata {
                id: "demo".into(),
                title: Some("New".into()),
                new_slug: None,
                expiry: Some(ArtifactExpiry::Never),
                lock_csp_self_contained: true,
            },
            ShareControlRequest::SetPassword {
                id: "demo".into(),
                password: Some("pw".into()),
            },
            ShareControlRequest::SetActiveVersion {
                id: "demo".into(),
                version: 2,
            },
            ShareControlRequest::DropVersion {
                id: "demo".into(),
                version: 1,
            },
            ShareControlRequest::Revoke { id: "demo".into() },
            ShareControlRequest::RevokeAll,
        ];
        for req in reqs {
            let json = serde_json::to_string(&req).unwrap();
            let decoded: ShareControlRequest = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, req);
        }

        let summary = ArtifactSummary {
            host_id: "ab".repeat(32),
            id: "my-demo".into(),
            title: "Demo".into(),
            url: "https://my-demo.share.example".into(),
            custom_slug: true,
            csp: ArtifactCsp::SelfContained,
            expiry: ArtifactExpiry::Never,
            password_protected: false,
            active_version: 1,
            total_bytes: 42,
            file_count: 1,
            project: None,
            publisher_machine: "laptop".into(),
            source_session_id: None,
            created_at: "2026-12-31T00:00:00Z".into(),
            updated_at: "2026-12-31T00:00:00Z".into(),
            expires_at: None,
        };
        let detail = ArtifactDetail {
            summary: summary.clone(),
            spa_fallback: false,
            files: vec![ArtifactFileEntry {
                path: "index.html".into(),
                blake3: "abc".into(),
                size: 42,
                content_type: "text/html".into(),
                is_entry: true,
            }],
            versions: vec![ArtifactVersionInfo {
                version: 1,
                note: None,
                total_bytes: 42,
                delta_bytes: 42,
                file_count: 1,
                created_at: "2026-12-31T00:00:00Z".into(),
            }],
            retention_limit: Some(5),
        };
        let status = ShareHostStatus {
            id: "ab".repeat(32),
            connected: true,
            route: Some(MachineRoute::Direct),
            error: None,
            active_artifacts: 1,
            used_bytes: 42,
            limits: Some(ShareHostLimits {
                max_artifact_bytes: 1024,
                max_files_per_artifact: 10,
                max_total_bytes: 10_240,
                max_versions_per_artifact: Some(5),
                allow_never_expire: false,
            }),
        };
        let replies = vec![
            ShareControlReply::Paired,
            ShareControlReply::Status(status),
            ShareControlReply::List(vec![summary]),
            ShareControlReply::Artifact(detail),
            ShareControlReply::File {
                file: ArtifactFileEntry {
                    path: "index.html".into(),
                    content_type: "text/html".into(),
                    size: 13,
                    blake3: "abc".into(),
                    is_entry: true,
                },
            },
            ShareControlReply::Bundle {
                files: vec![ArtifactFileEntry {
                    path: "a.bin".into(),
                    content_type: "application/octet-stream".into(),
                    size: 3,
                    blake3: "def".into(),
                    is_entry: false,
                }],
            },
            ShareControlReply::PublishPlan(PublishUploadPlan {
                upload_id: "u1".into(),
                missing_hashes: vec!["abc".into()],
                max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            }),
            ShareControlReply::BlobUploaded,
            ShareControlReply::Revoked,
            ShareControlReply::RevokedAll(3),
            ShareControlReply::Error(WireError::ShareSlugTaken {
                slug: "my-demo".into(),
                message: "already in use".into(),
            }),
        ];
        for reply in replies {
            let json = serde_json::to_string(&reply).unwrap();
            let decoded: ShareControlReply = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, reply);
        }
    }
}
