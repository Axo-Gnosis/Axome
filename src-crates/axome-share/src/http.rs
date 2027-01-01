//! Public read-only HTTP server for hosted artifacts with strict security
//! headers, subdomain routing, trusted-proxy handling, and password gating.

use crate::{
    crypto::{verify_password, CookieSigner},
    store::{valid_blake3, HttpArtifact, ShareStore},
};
use axome_protocol::share::{ArtifactCsp, UNLOCK_PATH};
use axum::{
    body::Body,
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode},
    response::Response,
    routing::any,
    Form, Router,
};
use ipnet::IpNet;
use parking_lot::Mutex;
use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use tokio_util::io::ReaderStream;

const COOKIE_NAME: &str = "__axome_share";
const COOKIE_TTL_SECS: i64 = 24 * 60 * 60;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const RATE_PRUNE_INTERVAL: Duration = Duration::from_secs(10);
const MAX_RATE_ENTRIES: usize = 16_384;
const MAX_ARGON2_PERMITS: usize = 4;

const UNLOCK_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none';";
const REFERRER_POLICY: &str = "no-referrer";
const NOSNIFF: &str = "nosniff";
const COOP: &str = "same-origin";
const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), payment=(), usb=()";
const ROBOTS_TAG: &str = "noindex, nofollow, noarchive";
const ROBOTS_TXT: &str = "User-agent: *\nDisallow: /\n";

#[derive(Clone)]
pub struct HttpState {
    pub store: Arc<ShareStore>,
    pub cookies: CookieSigner,
    pub trusted_proxies: Vec<IpNet>,
    pub rate_limiter: Arc<UnlockRateLimiter>,
    pub argon2_permits: Arc<Semaphore>,
}

impl HttpState {
    pub fn new(store: Arc<ShareStore>, cookies: CookieSigner, trusted_proxies: Vec<IpNet>) -> Self {
        let limit = store.limits().unlock_attempts_per_minute;
        let permits = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, MAX_ARGON2_PERMITS))
            .unwrap_or(MAX_ARGON2_PERMITS);
        Self {
            store,
            cookies,
            trusted_proxies,
            rate_limiter: Arc::new(UnlockRateLimiter::new(limit)),
            argon2_permits: Arc::new(Semaphore::new(permits)),
        }
    }
}

struct RateState {
    last_prune: Instant,
    windows: HashMap<(String, IpAddr), VecDeque<Instant>>,
}

/// Sliding-window per-`(artifact_id, visitor_ip)` rate limiter for unlock attempts.
pub struct UnlockRateLimiter {
    max_attempts: usize,
    state: Mutex<RateState>,
}

impl UnlockRateLimiter {
    pub fn new(max_attempts_per_minute: u32) -> Self {
        Self {
            max_attempts: max_attempts_per_minute.max(1) as usize,
            state: Mutex::new(RateState {
                last_prune: Instant::now(),
                windows: HashMap::new(),
            }),
        }
    }

    pub fn allow(&self, artifact_id: &str, visitor_ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut state = self.state.lock();
        if now.duration_since(state.last_prune) >= RATE_PRUNE_INTERVAL
            || state.windows.len() >= MAX_RATE_ENTRIES
        {
            state.windows.retain(|_, times| {
                while times
                    .front()
                    .is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW)
                {
                    times.pop_front();
                }
                !times.is_empty()
            });
            state.last_prune = now;
        }

        let key = (artifact_id.to_owned(), visitor_ip);
        if !state.windows.contains_key(&key) && state.windows.len() >= MAX_RATE_ENTRIES {
            let oldest_key = state
                .windows
                .iter()
                .min_by_key(|(_, times)| times.back().copied())
                .map(|(k, _)| k.clone());
            if let Some(oldest_key) = oldest_key {
                state.windows.remove(&oldest_key);
            }
        }

        let times = state.windows.entry(key).or_default();
        while times
            .front()
            .is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW)
        {
            times.pop_front();
        }
        if times.len() >= self.max_attempts {
            return false;
        }
        times.push_back(now);
        true
    }
}

#[derive(Deserialize)]
struct UnlockForm {
    password: String,
}

/// Build the public artifact HTTP router.
pub fn router(state: HttpState) -> Router {
    Router::new()
        .fallback(any(handle_request))
        .with_state(state)
}

async fn handle_request(
    State(state): State<HttpState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request<Body>,
) -> Response {
    let Some(host_header) = request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return plain_status(StatusCode::NOT_FOUND, "Not Found");
    };
    let Some(slug) = extract_slug(host_header, state.store.base_domain()) else {
        return plain_status(StatusCode::NOT_FOUND, "Not Found");
    };

    let method = request.method();
    let is_get = method == Method::GET;
    let is_head = method == Method::HEAD;
    let is_post = method == Method::POST;
    let raw_path = request.uri().path().to_owned();

    if raw_path == "/robots.txt" && (is_get || is_head) {
        let mut resp = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(if is_head {
                Body::empty()
            } else {
                Body::from(ROBOTS_TXT)
            })
            .expect("valid robots response");
        apply_common_security_headers(resp.headers_mut());
        return resp;
    }

    let lookup_store = Arc::clone(&state.store);
    let lookup_slug = slug;
    let artifact =
        match tokio::task::spawn_blocking(move || lookup_store.lookup_for_http(&lookup_slug)).await
        {
            Ok(Ok(Some(artifact))) => artifact,
            Ok(Ok(None)) => return plain_status(StatusCode::NOT_FOUND, "Not Found"),
            Ok(Err(error)) => {
                tracing::error!(?error, "artifact lookup failed");
                return plain_status(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
            }
            Err(error) => {
                tracing::error!(%error, "artifact lookup task panicked");
                return plain_status(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
            }
        };

    let (is_https, visitor_ip) =
        resolve_client_context(peer.ip(), request.headers(), &state.trusted_proxies);

    if raw_path == UNLOCK_PATH && is_post {
        return handle_unlock(state, artifact, is_https, visitor_ip, request).await;
    }

    if !is_get && !is_head {
        return plain_status(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
    }

    let password_protected = artifact.password_hash.is_some();
    if password_protected {
        let authorized = extract_cookie(request.headers(), COOKIE_NAME).is_some_and(|token| {
            state.cookies.verify_unlock_cookie(
                token,
                &artifact.id,
                &artifact.cookie_nonce,
                artifact.password_version,
            )
        });
        if !authorized {
            return unlock_page(StatusCode::UNAUTHORIZED, &artifact.title, None, is_head);
        }
    }

    serve_static(
        state,
        artifact,
        &raw_path,
        request.headers(),
        is_head,
        password_protected,
    )
    .await
}

async fn handle_unlock(
    state: HttpState,
    artifact: HttpArtifact,
    is_https: bool,
    visitor_ip: IpAddr,
    request: Request<Body>,
) -> Response {
    let Some(password_hash) = artifact.password_hash.clone() else {
        return redirect_home(None);
    };

    if !state.rate_limiter.allow(&artifact.id, visitor_ip) {
        return unlock_page(
            StatusCode::TOO_MANY_REQUESTS,
            &artifact.title,
            Some("Too many attempts. Please wait a minute and try again."),
            false,
        );
    }

    let Form(form) =
        match <Form<UnlockForm> as axum::extract::FromRequest<HttpState>>::from_request(
            request, &state,
        )
        .await
        {
            Ok(form) => form,
            Err(_) => {
                return unlock_page(
                    StatusCode::BAD_REQUEST,
                    &artifact.title,
                    Some("Invalid unlock request."),
                    false,
                );
            }
        };

    let Ok(permit) = Arc::clone(&state.argon2_permits).try_acquire_owned() else {
        let mut resp = plain_status(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
        return resp;
    };

    let verified = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        verify_password(&form.password, &password_hash)
    })
    .await
    .unwrap_or(false);
    if !verified {
        return unlock_page(
            StatusCode::UNAUTHORIZED,
            &artifact.title,
            Some("Incorrect password."),
            false,
        );
    }

    let token = state.cookies.sign_unlock_cookie(
        &artifact.id,
        &artifact.cookie_nonce,
        artifact.password_version,
        COOKIE_TTL_SECS,
    );
    let secure = if is_https { "; Secure" } else { "" };
    let cookie = format!(
        "{COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={COOKIE_TTL_SECS}{secure}"
    );
    redirect_home(Some(cookie))
}

async fn serve_static(
    state: HttpState,
    artifact: HttpArtifact,
    raw_path: &str,
    headers: &HeaderMap,
    is_head: bool,
    password_protected: bool,
) -> Response {
    let Some((normalized, had_trailing_slash)) = normalize_http_path(raw_path) else {
        return plain_status(StatusCode::NOT_FOUND, "Not Found");
    };

    let selected = if normalized.is_empty() {
        find_entry_file(&artifact)
    } else {
        let exact = if had_trailing_slash {
            let dir_index = format!("{normalized}/index.html");
            artifact
                .files
                .iter()
                .find(|f| f.path == dir_index)
                .or_else(|| artifact.files.iter().find(|f| f.path == normalized))
        } else {
            artifact.files.iter().find(|f| f.path == normalized)
        };
        exact.or_else(|| {
            if artifact.spa_fallback && should_spa_fallback(&normalized, headers) {
                find_entry_file(&artifact)
            } else {
                None
            }
        })
    };

    let Some(file) = selected else {
        return plain_status(StatusCode::NOT_FOUND, "Not Found");
    };
    if !valid_blake3(&file.blake3) {
        tracing::error!(blake3 = %file.blake3, "refusing invalid stored blake3 hash");
        return plain_status(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    }

    let csp = build_csp_header(&artifact.csp);
    let etag = format!("\"{}\"", file.blake3);

    if !password_protected && matches_if_none_match(headers, &etag) {
        let mut resp = Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .expect("valid 304 response");
        if let Err(error) = apply_artifact_headers(
            resp.headers_mut(),
            &file.content_type,
            &csp,
            false,
            Some(&etag),
        ) {
            tracing::error!(%error, "failed to construct artifact CSP header");
            return plain_status(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
        }
        return resp;
    }

    let body = if is_head {
        Body::empty()
    } else {
        let blob_path = state.store.blob_path(&file.blake3);
        let opened = match tokio::fs::File::open(&blob_path).await {
            Ok(opened) => opened,
            Err(error) => {
                tracing::error!(blake3 = %file.blake3, %error, "failed to open artifact blob");
                return plain_status(StatusCode::NOT_FOUND, "Not Found");
            }
        };
        Body::from_stream(ReaderStream::new(opened))
    };

    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, file.size.to_string())
        .body(body)
        .expect("valid artifact response");
    if let Err(error) = apply_artifact_headers(
        resp.headers_mut(),
        &file.content_type,
        &csp,
        password_protected,
        (!password_protected).then_some(etag.as_str()),
    ) {
        tracing::error!(%error, "failed to construct artifact CSP header");
        return plain_status(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    }
    resp
}

fn find_entry_file(artifact: &HttpArtifact) -> Option<&axome_protocol::share::ArtifactFileEntry> {
    artifact
        .files
        .iter()
        .find(|f| f.is_entry)
        .or_else(|| artifact.files.iter().find(|f| f.path == "index.html"))
        .or_else(|| artifact.files.first())
}

fn should_spa_fallback(path: &str, headers: &HeaderMap) -> bool {
    let accepts_html = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/html"));
    if accepts_html {
        return true;
    }
    let last_segment = path.rsplit('/').next().unwrap_or(path);
    !last_segment.contains('.')
}

/// Extract `<slug>` from `<slug>.<base_domain>` (lowercased, `:port` stripped).
pub fn extract_slug(host_header: &str, base_domain: &str) -> Option<String> {
    let base = base_domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if base.is_empty() {
        return None;
    }
    let host_no_port = if let Some(rest) = host_header.strip_prefix('[') {
        let end = rest.find(']')?;
        &host_header[..=end + 1]
    } else {
        host_header
            .rsplit_once(':')
            .filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
            .map_or(host_header, |(host, _)| host)
    };
    let host = host_no_port
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let suffix = format!(".{base}");
    let slug = host.strip_suffix(&suffix)?;
    if slug.is_empty() || slug.contains('.') {
        return None;
    }
    Some(slug.to_owned())
}

/// Resolve `(is_https, visitor_ip)` honoring forwarded headers only from `trusted_proxies`.
pub fn resolve_client_context(
    peer_ip: IpAddr,
    headers: &HeaderMap,
    trusted_proxies: &[IpNet],
) -> (bool, IpAddr) {
    let is_trusted = |ip: IpAddr| trusted_proxies.iter().any(|net| net.contains(&ip));
    if !is_trusted(peer_ip) {
        return (false, peer_ip);
    }

    // Use the rightmost non-empty token across all X-Forwarded-Proto headers
    // (the value appended by the trusted proxy directly connected to us).
    let is_https = headers
        .get_all("x-forwarded-proto")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .rfind(|proto| !proto.is_empty())
        .is_some_and(|proto| proto.eq_ignore_ascii_case("https"));

    let visitor_ip = {
        let parsed: Vec<IpAddr> = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .filter_map(|part| part.trim().parse::<IpAddr>().ok())
            .collect();
        parsed
            .iter()
            .rev()
            .copied()
            .find(|ip| !is_trusted(*ip))
            .or_else(|| parsed.first().copied())
            .unwrap_or(peer_ip)
    };

    (is_https, visitor_ip)
}

/// Build the `Content-Security-Policy` header string from an [`ArtifactCsp`].
pub fn build_csp_header(csp: &ArtifactCsp) -> String {
    let (connect_src, img_src, script_src) = match csp {
        ArtifactCsp::SelfContained => (&[][..], &[][..], &[][..]),
        ArtifactCsp::External {
            connect_src,
            img_src,
            script_src,
        } => (
            connect_src.as_slice(),
            img_src.as_slice(),
            script_src.as_slice(),
        ),
    };
    let append = |base: &str, extra: &[String]| {
        if extra.is_empty() {
            base.to_owned()
        } else {
            format!("{base} {}", extra.join(" "))
        }
    };
    let script = append("'self' 'unsafe-inline' 'wasm-unsafe-eval'", script_src);
    let img = append("'self' data: blob:", img_src);
    let connect = if connect_src.is_empty() {
        "'none'".to_owned()
    } else {
        connect_src.join(" ")
    };
    format!(
        "default-src 'self' data: blob:; script-src {script}; style-src 'self' 'unsafe-inline'; img-src {img}; font-src 'self' data:; connect-src {connect}; form-action 'none'; base-uri 'self'; frame-ancestors 'none';"
    )
}

fn apply_common_security_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static(REFERRER_POLICY),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static(NOSNIFF),
    );
    headers.insert("cross-origin-opener-policy", HeaderValue::from_static(COOP));
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static(PERMISSIONS_POLICY),
    );
    headers.insert("x-robots-tag", HeaderValue::from_static(ROBOTS_TAG));
}

fn apply_artifact_headers(
    headers: &mut HeaderMap,
    content_type: &str,
    csp: &str,
    password_protected: bool,
    etag: Option<&str>,
) -> Result<(), header::InvalidHeaderValue> {
    let ct = HeaderValue::from_str(content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let csp_val = HeaderValue::from_str(csp)?;
    headers.insert(header::CONTENT_TYPE, ct);
    headers.insert(header::CONTENT_SECURITY_POLICY, csp_val);
    apply_common_security_headers(headers);
    if password_protected {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    } else {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=60, must-revalidate"),
        );
        if let Some(etag) = etag {
            if let Ok(val) = HeaderValue::from_str(etag) {
                headers.insert(header::ETAG, val);
            }
        }
    }
    Ok(())
}

/// Normalize an HTTP request path, percent-decoding each segment safely and
/// stripping a single trailing slash for directory/SPA lookups.
fn normalize_http_path(raw: &str) -> Option<(String, bool)> {
    let rest = raw.strip_prefix('/')?;
    if rest.is_empty() {
        return Some((String::new(), false));
    }
    let (trimmed, had_trailing_slash) = match rest.strip_suffix('/') {
        Some(stripped) => (stripped, true),
        None => (rest, false),
    };
    if trimmed.is_empty() {
        return None;
    }

    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        let decoded = percent_decode_segment(seg)?;
        parts.push(decoded);
    }
    Some((parts.join("/"), had_trailing_slash))
}

fn percent_decode_segment(seg: &str) -> Option<String> {
    if seg.is_empty() {
        return None;
    }
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded.is_empty()
        || decoded == "."
        || decoded == ".."
        || decoded.contains('\0')
        || decoded.contains('/')
        || decoded.contains('\\')
        || decoded.chars().any(char::is_control)
    {
        return None;
    }
    Some(decoded)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn extract_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(raw) = value.to_str() else { continue };
        for pair in raw.split(';') {
            let pair = pair.trim();
            if let Some((k, v)) = pair.split_once('=') {
                if k.trim() == name {
                    return Some(v.trim());
                }
            }
        }
    }
    None
}

fn matches_if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|candidate| candidate == "*" || candidate == etag)
}

fn redirect_home(set_cookie: Option<String>) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, "/")
        .header(header::CACHE_CONTROL, "private, no-store");
    if let Some(cookie) = set_cookie {
        builder = builder.header(header::SET_COOKIE, cookie);
    }
    let mut resp = builder
        .body(Body::empty())
        .expect("valid redirect response");
    apply_common_security_headers(resp.headers_mut());
    resp
}

fn plain_status(status: StatusCode, body: &'static str) -> Response {
    let mut resp = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(body))
        .expect("valid status response");
    apply_common_security_headers(resp.headers_mut());
    resp
}

fn unlock_page(status: StatusCode, title: &str, error: Option<&str>, is_head: bool) -> Response {
    let escaped_title = escape_html(title);
    let error_html = error
        .map(|msg| format!("<p class=\"err\">{}</p>", escape_html(msg)))
        .unwrap_or_default();
    let html = format!(
        "<!doctype html>\n\
<html lang=\"en\">\n\
<head>\n\
<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
<title>{escaped_title} — Unlock</title>\n\
<style>\n\
:root{{color-scheme:light dark;font-family:system-ui,sans-serif;}}\n\
body{{margin:0;min-height:100vh;display:grid;place-items:center;padding:1.5rem;box-sizing:border-box;}}\n\
main{{width:100%;max-width:22rem;padding:1.75rem;border:1px solid color-mix(in srgb,CanvasText 16%,transparent);border-radius:12px;}}\n\
h1{{margin:0 0 .5rem;font-size:1.1rem;font-weight:600;}}\n\
p{{margin:0 0 1rem;font-size:.9rem;opacity:.75;}}\n\
.err{{color:#d93025;opacity:1;}}\n\
label{{display:block;font-size:.85rem;margin-bottom:.35rem;}}\n\
input,button{{width:100%;box-sizing:border-box;font:inherit;padding:.55rem .7rem;border-radius:8px;}}\n\
input{{border:1px solid color-mix(in srgb,CanvasText 24%,transparent);background:Canvas;color:CanvasText;margin-bottom:.85rem;}}\n\
button{{border:0;background:CanvasText;color:Canvas;font-weight:600;cursor:pointer;}}\n\
</style>\n\
</head>\n\
<body>\n\
<main>\n\
<h1>{escaped_title}</h1>\n\
<p>This shared artifact is password protected.</p>\n\
{error_html}\n\
<form method=\"post\" action=\"{UNLOCK_PATH}\">\n\
<label for=\"pw\">Password</label>\n\
<input id=\"pw\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required autofocus>\n\
<button type=\"submit\">Unlock</button>\n\
</form>\n\
</main>\n\
</body>\n\
</html>\n"
    );
    let mut resp = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CONTENT_SECURITY_POLICY, UNLOCK_CSP)
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(if is_head {
            Body::empty()
        } else {
            Body::from(html)
        })
        .expect("valid unlock response");
    apply_common_security_headers(resp.headers_mut());
    resp
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_rightmost_x_forwarded_proto() {
        let trusted = vec!["127.0.0.1/8".parse().unwrap()];
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();

        let mut h = HeaderMap::new();
        h.insert("x-forwarded-proto", HeaderValue::from_static("http, https"));
        assert!(resolve_client_context(loopback, &h, &trusted).0);

        let mut spoofed = HeaderMap::new();
        spoofed.insert("x-forwarded-proto", HeaderValue::from_static("https, http"));
        assert!(!resolve_client_context(loopback, &spoofed, &trusted).0);

        let mut multi = HeaderMap::new();
        multi.append("x-forwarded-proto", HeaderValue::from_static("https"));
        multi.append("x-forwarded-proto", HeaderValue::from_static("http"));
        assert!(!resolve_client_context(loopback, &multi, &trusted).0);

        let mut multi_https = HeaderMap::new();
        multi_https.append("x-forwarded-proto", HeaderValue::from_static("http"));
        multi_https.append("x-forwarded-proto", HeaderValue::from_static("https, "));
        assert!(resolve_client_context(loopback, &multi_https, &trusted).0);
    }

    #[test]
    fn resolves_rightmost_untrusted_x_forwarded_for_across_headers() {
        let trusted = vec![
            "127.0.0.1/8".parse().unwrap(),
            "10.0.0.0/8".parse().unwrap(),
        ];
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();

        let mut h = HeaderMap::new();
        h.append("x-forwarded-for", HeaderValue::from_static("1.2.3.4"));
        h.append(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.42, 10.0.0.5"),
        );
        assert_eq!(
            resolve_client_context(loopback, &h, &trusted).1,
            "203.0.113.42".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn normalizes_and_percent_decodes_http_paths() {
        assert_eq!(normalize_http_path("/"), Some((String::new(), false)));
        assert_eq!(
            normalize_http_path("/my%20chart.png"),
            Some(("my chart.png".into(), false))
        );
        assert_eq!(
            normalize_http_path("/caf%C3%A9.html"),
            Some(("café.html".into(), false))
        );
        assert_eq!(
            normalize_http_path("/dashboard/"),
            Some(("dashboard".into(), true))
        );
        for bad in [
            "//",
            "/a//b",
            "/a/./b",
            "/%2e%2e/secret",
            "/a%2fb",
            "/a%5cb",
            "/a%00b",
            "/a%0ab",
            "/bad%2",
            "/bad%ZZ",
        ] {
            assert_eq!(normalize_http_path(bad), None, "expected None for {bad:?}");
        }
    }
}
