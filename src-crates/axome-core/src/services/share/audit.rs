//! Pure path scrubbing and byte-level secret scanning for staged web artifacts.

use std::fs;
use std::path::Path;

use axome_protocol::share::{ArtifactAuditFinding, ArtifactAuditSeverity};

use super::stage::lowercase_ext;

const SENSITIVE_FILENAMES: &[&str] = &[".npmrc", "id_rsa", "id_ed25519", "credentials.json"];
const SENSITIVE_EXTENSIONS: &[&str] = &["pem", "key"];

pub(super) fn build_cwd_needles(cwd: &Path) -> Vec<String> {
    let mut cwd_needles = Vec::new();
    let raw_cwd = cwd.to_string_lossy().trim_end_matches('/').to_owned();
    if !raw_cwd.is_empty() && raw_cwd != "/" {
        cwd_needles.push(raw_cwd);
    }
    if let Ok(canon) = fs::canonicalize(cwd) {
        let canon_str = canon.to_string_lossy().trim_end_matches('/').to_owned();
        if !canon_str.is_empty() && canon_str != "/" && !cwd_needles.contains(&canon_str) {
            cwd_needles.push(canon_str);
        }
    }
    cwd_needles
}

fn replace_and_count(input: &str, needle: &str, replacement: &str) -> Option<(String, u32)> {
    let mut rest = input;
    let mut count = 0u32;
    let mut out = String::new();
    while let Some(pos) = rest.find(needle) {
        if count == 0 {
            out.reserve(input.len());
        }
        out.push_str(&rest[..pos]);
        out.push_str(replacement);
        rest = &rest[pos + needle.len()..];
        count = count.saturating_add(1);
    }
    if count == 0 {
        None
    } else {
        out.push_str(rest);
        Some((out, count))
    }
}

pub(super) fn scrub_text(
    text: String,
    cwd_needles: &[String],
    home_needle: Option<&str>,
) -> (String, u32) {
    let mut out = text;
    let mut count = 0u32;
    for needle in cwd_needles {
        if let Some((replaced, hits)) = replace_and_count(&out, needle, "<project>") {
            out = replaced;
            count = count.saturating_add(hits);
        }
    }
    if let Some(home) = home_needle {
        if let Some((replaced, hits)) = replace_and_count(&out, home, "~") {
            out = replaced;
            count = count.saturating_add(hits);
        }
    }
    (out, count)
}

pub(super) fn is_sensitive_filename(rel_path: &str) -> bool {
    let file_name = Path::new(rel_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(rel_path)
        .to_ascii_lowercase();
    if SENSITIVE_FILENAMES.contains(&file_name.as_str()) {
        return true;
    }
    let ext = lowercase_ext(&file_name);
    ext.as_deref()
        .is_some_and(|e| SENSITIVE_EXTENSIONS.contains(&e))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn is_word_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

fn count_while(bytes: &[u8], start: usize, pred: impl Fn(u8) -> bool) -> usize {
    let mut n = 0;
    while start + n < bytes.len() && pred(bytes[start + n]) {
        n += 1;
    }
    n
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_bearer_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-'
}

fn has_prefixed_secret(
    bytes: &[u8],
    prefix: &[u8],
    min_len: usize,
    pred: impl Fn(u8) -> bool,
) -> bool {
    let mut offset = 0;
    while let Some(pos) = find_bytes(&bytes[offset..], prefix) {
        let idx = offset + pos;
        if is_word_boundary_before(bytes, idx) {
            let run = count_while(bytes, idx + prefix.len(), &pred);
            if run >= min_len {
                return true;
            }
        }
        offset = idx + prefix.len();
    }
    false
}

fn has_private_key_header(bytes: &[u8]) -> bool {
    const BEGIN: &[u8] = b"-----BEGIN ";
    const END: &[u8] = b" PRIVATE KEY-----";
    let mut offset = 0;
    while let Some(pos) = find_bytes(&bytes[offset..], BEGIN) {
        let start = offset + pos + BEGIN.len();
        if let Some(end) = find_bytes(&bytes[start..], END) {
            if end < 64 {
                return true;
            }
        }
        offset = start;
    }
    false
}

fn has_jwt(bytes: &[u8]) -> bool {
    let mut offset = 0;
    while let Some(pos) = find_bytes(&bytes[offset..], b"eyJ") {
        let idx = offset + pos;
        if is_word_boundary_before(bytes, idx) {
            let seg1 = count_while(bytes, idx, is_token_char);
            if seg1 >= 13 && idx + seg1 < bytes.len() && bytes[idx + seg1] == b'.' {
                let s2 = idx + seg1 + 1;
                if bytes[s2..].starts_with(b"eyJ") {
                    let seg2 = count_while(bytes, s2, is_token_char);
                    if seg2 >= 13 && s2 + seg2 < bytes.len() && bytes[s2 + seg2] == b'.' {
                        let s3 = s2 + seg2 + 1;
                        let seg3 = count_while(bytes, s3, is_token_char);
                        if seg3 >= 10 {
                            return true;
                        }
                    }
                }
            }
        }
        offset = idx + 3;
    }
    false
}

/// Scans raw bytes for ASCII secret patterns without mutating the input or allocating a lossy
/// UTF-8 copy. Files containing a `0x00` NUL byte (including UTF-16LE/BE text) are treated as
/// binary and skipped.
pub(super) fn scan_bytes_secrets(
    rel_path: &str,
    bytes: &[u8],
    severity: ArtifactAuditSeverity,
) -> Vec<ArtifactAuditFinding> {
    if bytes.contains(&0) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let mut push = |kind: &str, detail: &str| {
        findings.push(ArtifactAuditFinding {
            severity,
            kind: kind.to_owned(),
            path: rel_path.to_owned(),
            detail: detail.to_owned(),
        });
    };

    if has_prefixed_secret(bytes, b"sk-ant-", 8, is_token_char) {
        push("anthropic_api_key", "Possible Anthropic API key detected");
    }
    if has_prefixed_secret(bytes, b"sk-proj-", 8, is_token_char) {
        push("openai_api_key", "Possible OpenAI project API key detected");
    }
    if has_prefixed_secret(bytes, b"sk-", 20, is_alnum) {
        push("api_key", "Possible secret API key (sk-...) detected");
    }
    if has_prefixed_secret(bytes, b"ghp_", 10, is_alnum) {
        push(
            "github_token",
            "Possible GitHub personal access token detected",
        );
    }
    if has_prefixed_secret(bytes, b"github_pat_", 10, |b| {
        b.is_ascii_alphanumeric() || b == b'_'
    }) {
        push("github_pat", "Possible GitHub fine-grained token detected");
    }
    if has_prefixed_secret(bytes, b"AKIA", 16, |b| {
        b.is_ascii_uppercase() || b.is_ascii_digit()
    }) {
        push("aws_access_key", "Possible AWS access key ID detected");
    }
    if has_private_key_header(bytes) {
        push("private_key", "PEM private key header detected");
    }
    if has_jwt(bytes) {
        push("jwt", "Possible JSON Web Token detected");
    }
    if has_prefixed_secret(bytes, b"Bearer ", 20, is_bearer_char) {
        push("bearer_token", "Possible Bearer token detected");
    }

    findings
}
