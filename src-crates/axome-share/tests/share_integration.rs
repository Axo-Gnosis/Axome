use axome_client::{
    transport::{builder_with_alpn, EndpointAddr},
    wire::{
        read_frame_with_limit, read_raw_frame_with_limit, write_frame_with_limit,
        write_raw_frame_parts,
    },
    Identity,
};
use axome_protocol::{
    pairing::{PairKind, PairLink},
    rpc::{WireError, MAX_FRAME_BYTES},
    share::{
        ArtifactCsp, ArtifactExpiry, ArtifactFileEntry, ShareControlReply, ShareControlRequest,
        SHARE_ALPN,
    },
};
use axome_share::{
    config::{ShareConfig, ShareDirs, ShareLimitsConfig},
    crypto::CookieSigner,
    http::{resolve_client_context, router, HttpState},
    start_daemon,
    store::{PublishBeginInput, ShareStore, UpdateMetadataInput},
};
use axum::http::{HeaderMap, HeaderValue};
use iroh::{endpoint::PortmapperConfig, RelayMode, TransportAddr};
use rusqlite::Connection;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

fn make_entry(path: &str, bytes: &[u8], content_type: &str, is_entry: bool) -> ArtifactFileEntry {
    ArtifactFileEntry {
        path: path.to_owned(),
        blake3: blake3::hash(bytes).to_hex().to_string(),
        size: bytes.len() as u64,
        content_type: content_type.to_owned(),
        is_entry,
    }
}

#[allow(clippy::too_many_arguments)]
fn publish_files(
    store: &ShareStore,
    existing_id: Option<&str>,
    custom_slug: Option<&str>,
    title: &str,
    csp: ArtifactCsp,
    spa_fallback: bool,
    expiry: Option<ArtifactExpiry>,
    password: Option<&str>,
    files: Vec<(&str, &[u8], &str, bool)>,
) -> Result<axome_protocol::share::ArtifactDetail, WireError> {
    let entries: Vec<ArtifactFileEntry> = files
        .iter()
        .map(|(p, b, ct, e)| make_entry(p, b, ct, *e))
        .collect();
    let blob_map: HashMap<String, Vec<u8>> = files
        .iter()
        .map(|(_, b, _, _)| (blake3::hash(b).to_hex().to_string(), b.to_vec()))
        .collect();

    let plan = store.publish_begin(PublishBeginInput {
        existing_id: existing_id.map(str::to_owned),
        custom_slug: custom_slug.map(str::to_owned),
        title: title.to_owned(),
        note: None,
        csp,
        spa_fallback,
        expiry,
        password: password.map(str::to_owned),
        project: Some("axome".into()),
        publisher_machine: "test-box".into(),
        source_session_id: Some("sess-1".into()),
        files: entries,
    })?;

    for hash in &plan.missing_hashes {
        let bytes = blob_map.get(hash).expect("missing hash present in map");
        store.upload_blob(&plan.upload_id, hash, bytes)?;
    }

    store.publish_commit(&plan.upload_id)
}

struct HttpReply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl HttpReply {
    fn header(&self, name: &str) -> Option<&str> {
        let needle = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == needle)
            .map(|(_, v)| v.as_str())
    }
}

async fn send_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> HttpReply {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).await.unwrap();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, body_part) = raw.split_once("\r\n\r\n").expect("valid HTTP response");
    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("numeric status");
    let headers = lines
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect();
    HttpReply {
        status,
        headers,
        body: body_part.to_owned(),
    }
}

async fn iroh_call(
    conn: &iroh::endpoint::Connection,
    req: &ShareControlRequest,
) -> ShareControlReply {
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    write_frame_with_limit(&mut send, req, MAX_FRAME_BYTES)
        .await
        .unwrap();
    send.finish().unwrap();
    read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES)
        .await
        .unwrap()
}

async fn iroh_upload_blob(
    conn: &iroh::endpoint::Connection,
    upload_id: &str,
    blake3: &str,
    bytes: &[u8],
) -> ShareControlReply {
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let req = ShareControlRequest::UploadBlob {
        upload_id: upload_id.to_owned(),
        blake3: blake3.to_owned(),
        size: bytes.len() as u64,
    };
    write_frame_with_limit(&mut send, &req, MAX_FRAME_BYTES)
        .await
        .unwrap();
    write_raw_frame_parts(&mut send, &[], bytes, MAX_FRAME_BYTES)
        .await
        .unwrap();
    send.finish().unwrap();
    read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES)
        .await
        .unwrap()
}

async fn connect_share_client(
    identity: &Identity,
    target: EndpointAddr,
) -> (iroh::Endpoint, iroh::endpoint::Connection) {
    let endpoint = builder_with_alpn(identity, SHARE_ALPN, false)
        .relay_mode(RelayMode::Disabled)
        .portmapper_config(PortmapperConfig::Disabled)
        .clear_ip_transports()
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let conn = endpoint.connect(target, SHARE_ALPN).await.unwrap();
    (endpoint, conn)
}

#[test]
fn publish_delta_dedup_rollback_and_retention() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ShareStore::open(
        tmp.path(),
        "share.example".into(),
        ShareLimitsConfig {
            max_versions_per_artifact: Some(2),
            ..Default::default()
        },
    )
    .unwrap();

    // Reject path traversal & reserved __axome_unlock
    let bad = publish_files(
        &store,
        None,
        Some("bad-path"),
        "Bad",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days7),
        None,
        vec![("../secret", b"nope", "text/plain", true)],
    );
    assert!(matches!(bad, Err(WireError::InvalidArgument { .. })));

    let reserved = publish_files(
        &store,
        None,
        Some("reserved-path"),
        "Bad",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days7),
        None,
        vec![("__axome_unlock", b"nope", "text/plain", true)],
    );
    assert!(matches!(reserved, Err(WireError::InvalidArgument { .. })));

    // Require expiry on new artifact
    let missing_exp = publish_files(
        &store,
        None,
        Some("no-expiry"),
        "No Expiry",
        ArtifactCsp::SelfContained,
        false,
        None,
        None,
        vec![("index.html", b"x", "text/html", true)],
    );
    assert!(matches!(
        missing_exp,
        Err(WireError::InvalidArgument { .. })
    ));

    // v1: two files
    let shared_css = b"body { color: black; }";
    let v1_html = b"<h1>v1</h1>";
    let v1 = publish_files(
        &store,
        None,
        Some("my-app"),
        "My App",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days30),
        None,
        vec![
            ("index.html", v1_html, "text/html", true),
            ("style.css", shared_css, "text/css", false),
        ],
    )
    .unwrap();
    assert_eq!(v1.summary.id, "my-app");
    assert_eq!(v1.summary.active_version, 1);
    assert_eq!(v1.summary.expiry, ArtifactExpiry::Days30);
    assert_eq!(
        v1.versions[0].delta_bytes,
        (shared_css.len() + v1_html.len()) as u64
    );

    // Slug collision returns ShareSlugTaken
    let taken = publish_files(
        &store,
        None,
        Some("my-app"),
        "Other",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days30),
        None,
        vec![("index.html", b"x", "text/html", true)],
    );
    assert!(matches!(taken, Err(WireError::ShareSlugTaken { .. })));

    // v2: shared CSS should NOT be requested again (delta dedup!) and expiry: None preserves v1's expiry
    let v2_html = b"<h1>v2</h1>";
    let v2_plan = store
        .publish_begin(PublishBeginInput {
            existing_id: Some("my-app".into()),
            custom_slug: None,
            title: "My App v2".into(),
            note: Some("second".into()),
            csp: ArtifactCsp::External {
                connect_src: vec!["https://api.example".into()],
                img_src: vec![],
                script_src: vec![],
            },
            spa_fallback: false,
            expiry: None,
            password: None,
            project: None,
            publisher_machine: "test".into(),
            source_session_id: None,
            files: vec![
                make_entry("index.html", v2_html, "text/html", true),
                make_entry("style.css", shared_css, "text/css", false),
            ],
        })
        .unwrap();
    assert_eq!(
        v2_plan.missing_hashes,
        vec![blake3::hash(v2_html).to_hex().to_string()]
    );
    store
        .upload_blob(&v2_plan.upload_id, &blake3::hash(v2_html).to_hex(), v2_html)
        .unwrap();
    let v2 = store.publish_commit(&v2_plan.upload_id).unwrap();
    assert_eq!(v2.summary.active_version, 2);
    assert_eq!(v2.versions[0].delta_bytes, v2_html.len() as u64);
    assert_eq!(v2.summary.expires_at, v1.summary.expires_at);
    assert_eq!(v2.summary.expiry, ArtifactExpiry::Days30);

    // v3: retention=2 prunes v1, keeps v3 and v2; explicit expiry updates expires_at & expiry_kind
    let v3 = publish_files(
        &store,
        Some("my-app"),
        None,
        "My App v3",
        ArtifactCsp::External {
            connect_src: vec!["https://api.example".into()],
            img_src: vec![],
            script_src: vec![],
        },
        false,
        Some(ArtifactExpiry::Days90),
        None,
        vec![
            ("index.html", b"<h1>v3</h1>", "text/html", true),
            ("style.css", shared_css, "text/css", false),
        ],
    )
    .unwrap();
    let kept_versions: Vec<u32> = v3.versions.iter().map(|v| v.version).collect();
    assert_eq!(kept_versions, vec![3, 2]);
    assert_eq!(v3.summary.expiry, ArtifactExpiry::Days90);

    // Rollback to v2, refuse dropping active v2, drop v3
    let rolled = store.set_active_version("my-app", 2).unwrap();
    assert_eq!(rolled.summary.active_version, 2);
    let (_, blob_path) = store.inspect_for_read_file("my-app", "index.html").unwrap();
    assert_eq!(std::fs::read(blob_path).unwrap(), v2_html);
    assert!(matches!(
        store.drop_version("my-app", 2),
        Err(WireError::InvalidArgument { .. })
    ));
    let dropped = store.drop_version("my-app", 3).unwrap();
    assert_eq!(dropped.versions.len(), 1);

    // Rename + lock CSP self-contained
    let renamed = store
        .update_metadata(UpdateMetadataInput {
            id: "my-app".into(),
            title: Some("Renamed".into()),
            new_slug: Some("new-app".into()),
            expiry: None,
            lock_csp_self_contained: true,
        })
        .unwrap();
    assert_eq!(renamed.summary.id, "new-app");
    assert_eq!(renamed.summary.csp, ArtifactCsp::SelfContained);
    assert!(matches!(
        store.inspect("my-app"),
        Err(WireError::NotFound { .. })
    ));

    // Retention = Some(0) (overwrite-only mode)
    let tmp0 = tempfile::tempdir().unwrap();
    let store0 = ShareStore::open(
        tmp0.path(),
        "share.example".into(),
        ShareLimitsConfig {
            max_versions_per_artifact: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    let a1 = publish_files(
        &store0,
        None,
        Some("overwrite"),
        "One",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days7),
        None,
        vec![("index.html", b"one", "text/html", true)],
    )
    .unwrap();
    assert_eq!(a1.versions.len(), 1);
    let a2 = publish_files(
        &store0,
        Some("overwrite"),
        None,
        "Two",
        ArtifactCsp::SelfContained,
        false,
        None,
        None,
        vec![("index.html", b"two", "text/html", true)],
    )
    .unwrap();
    assert_eq!(a2.summary.active_version, 2);
    assert_eq!(a2.summary.expires_at, a1.summary.expires_at);
    assert_eq!(
        a2.versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![2]
    );
}

#[test]
fn publish_commit_keeps_staging_retryable_on_slug_conflict() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ShareStore::open(
        tmp.path(),
        "share.example".into(),
        ShareLimitsConfig::default(),
    )
    .unwrap();

    let html = b"<h1>staged</h1>";
    let hash = blake3::hash(html).to_hex().to_string();
    let plan = store
        .publish_begin(PublishBeginInput {
            existing_id: None,
            custom_slug: Some("race-slug".into()),
            title: "Race".into(),
            note: None,
            csp: ArtifactCsp::SelfContained,
            spa_fallback: false,
            expiry: Some(ArtifactExpiry::Days7),
            password: None,
            project: None,
            publisher_machine: "test".into(),
            source_session_id: None,
            files: vec![make_entry("index.html", html, "text/html", true)],
        })
        .unwrap();
    store.upload_blob(&plan.upload_id, &hash, html).unwrap();

    // Another writer takes the slug before commit.
    publish_files(
        &store,
        None,
        Some("race-slug"),
        "Winner",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days7),
        None,
        vec![("index.html", b"winner", "text/html", true)],
    )
    .unwrap();

    assert!(matches!(
        store.publish_commit(&plan.upload_id),
        Err(WireError::ShareSlugTaken { .. })
    ));

    // After the conflicting artifact is revoked, the staged session is still retryable.
    store.revoke("race-slug").unwrap();
    let committed = store.publish_commit(&plan.upload_id).unwrap();
    assert_eq!(committed.summary.id, "race-slug");
    assert_eq!(committed.summary.title, "Race");
}

#[test]
fn strict_csp_validation_rejects_injection_and_non_origins() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ShareStore::open(
        tmp.path(),
        "share.example".into(),
        ShareLimitsConfig::default(),
    )
    .unwrap();

    for ok in [
        "https://api.example.com",
        "https://*.example.com:8443/v1",
        "http://127.0.0.1:3000",
        "http://[::1]:8080",
    ] {
        let res = publish_files(
            &store,
            None,
            None,
            "Valid CSP",
            ArtifactCsp::External {
                connect_src: vec![ok.into()],
                img_src: vec![],
                script_src: vec![],
            },
            false,
            Some(ArtifactExpiry::Days7),
            None,
            vec![("index.html", b"ok", "text/html", true)],
        );
        assert!(res.is_ok(), "expected valid CSP origin: {ok}: {res:?}");
    }

    for bad in [
        "",
        "*",
        "javascript:alert(1)",
        "data:text/html,<script>",
        "https://",
        "https://api.example.com; script-src 'unsafe-eval'",
        "https://api.example.com, https://evil.com",
        "https://api.example.com'unsafe-inline'",
        "https://api.example.com\"foo",
        "https://api.example.com\\bar",
        "https://api.example.com with-space",
        "https://api.example.com\nX-Evil: 1",
        "https://user@api.example.com",
        "https://api.example.com?query=1",
        "https://api.example.com#frag",
        "https://api.example.com:0",
        "https://a.*.example.com",
    ] {
        let res = publish_files(
            &store,
            None,
            None,
            "Bad CSP",
            ArtifactCsp::External {
                connect_src: vec![bad.into()],
                img_src: vec![],
                script_src: vec![],
            },
            false,
            Some(ArtifactExpiry::Days7),
            None,
            vec![("index.html", b"bad", "text/html", true)],
        );
        assert!(
            matches!(res, Err(WireError::InvalidArgument { .. })),
            "expected invalid CSP origin rejected: {bad:?}, got {res:?}"
        );
    }
}

#[tokio::test]
async fn http_password_gate_rate_limit_cookie_invalidation_and_headers() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(
        ShareStore::open(
            tmp.path(),
            "share.example".into(),
            ShareLimitsConfig {
                unlock_attempts_per_minute: 3,
                ..Default::default()
            },
        )
        .unwrap(),
    );

    // Public SPA artifact with External CSP, percent-encoded names, and directory index
    let pub_html = b"<!doctype html><html><body>SPA</body></html>";
    let chart_png = b"PNG-CHART-DATA";
    let cafe_html = b"<h1>Cafe</h1>";
    let docs_html = b"<h1>Docs Index</h1>";
    let pub_art = publish_files(
        &store,
        None,
        Some("public-app"),
        "Public App",
        ArtifactCsp::External {
            connect_src: vec!["https://api.example".into()],
            img_src: vec!["https://cdn.example".into()],
            script_src: vec![],
        },
        true,
        Some(ArtifactExpiry::Days30),
        None,
        vec![
            ("index.html", pub_html, "text/html; charset=utf-8", true),
            ("my chart.png", chart_png, "image/png", false),
            ("café.html", cafe_html, "text/html; charset=utf-8", false),
            (
                "docs/index.html",
                docs_html,
                "text/html; charset=utf-8",
                false,
            ),
        ],
    )
    .unwrap();

    // Password-protected artifact
    let secret_html = b"<h1>Top Secret</h1>";
    publish_files(
        &store,
        None,
        Some("secret-app"),
        "Secret <App>",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days30),
        Some("correct-horse"),
        vec![("index.html", secret_html, "text/html; charset=utf-8", true)],
    )
    .unwrap();

    let trusted = vec!["127.0.0.1/8".parse().unwrap()];
    let cookies = CookieSigner::load_or_create(tmp.path()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(HttpState::new(Arc::clone(&store), cookies, trusted));
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    // Bare domain & unknown host -> 404
    assert_eq!(
        send_http(addr, "GET", "/", "share.example", &[], "")
            .await
            .status,
        404
    );
    assert_eq!(
        send_http(addr, "GET", "/", "a.other.example", &[], "")
            .await
            .status,
        404
    );

    // /robots.txt -> 200
    let robots = send_http(
        addr,
        "GET",
        "/robots.txt",
        "secret-app.share.example",
        &[],
        "",
    )
    .await;
    assert_eq!(robots.status, 200);
    assert!(robots.body.contains("Disallow: /"));

    // Public artifact headers + ETag 304 + SPA fallback
    let ok = send_http(addr, "GET", "/", "public-app.share.example", &[], "").await;
    assert_eq!(ok.status, 200);
    assert_eq!(ok.body, std::str::from_utf8(pub_html).unwrap());
    assert_eq!(ok.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(ok.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(ok.header("cross-origin-opener-policy"), Some("same-origin"));
    assert!(ok
        .header("permissions-policy")
        .unwrap()
        .contains("camera=()"));
    assert_eq!(
        ok.header("x-robots-tag"),
        Some("noindex, nofollow, noarchive")
    );
    let csp = ok.header("content-security-policy").unwrap();
    assert!(csp.contains("connect-src https://api.example"));
    assert!(csp.contains("img-src 'self' data: blob: https://cdn.example"));
    let etag = ok.header("etag").unwrap().to_owned();
    let index_hash = pub_art
        .files
        .iter()
        .find(|f| f.path == "index.html")
        .unwrap()
        .blake3
        .as_str();
    assert_eq!(etag, format!("\"{index_hash}\""));

    let not_mod = send_http(
        addr,
        "GET",
        "/",
        "public-app.share.example",
        &[("If-None-Match", &etag)],
        "",
    )
    .await;
    assert_eq!(not_mod.status, 304);

    // Percent-encoded spaces, non-ASCII UTF-8, directory index, trailing-slash SPA route, HEAD
    let chart = send_http(
        addr,
        "GET",
        "/my%20chart.png",
        "public-app.share.example",
        &[],
        "",
    )
    .await;
    assert_eq!(chart.status, 200);
    assert_eq!(chart.body, std::str::from_utf8(chart_png).unwrap());

    let chart_head = send_http(
        addr,
        "HEAD",
        "/my%20chart.png",
        "public-app.share.example",
        &[],
        "",
    )
    .await;
    assert_eq!(chart_head.status, 200);
    assert_eq!(
        chart_head.header("content-length"),
        Some(chart_png.len().to_string().as_str())
    );
    assert!(chart_head.body.is_empty());

    let cafe = send_http(
        addr,
        "GET",
        "/caf%C3%A9.html",
        "public-app.share.example",
        &[],
        "",
    )
    .await;
    assert_eq!(cafe.status, 200);
    assert_eq!(cafe.body, std::str::from_utf8(cafe_html).unwrap());

    let docs = send_http(addr, "GET", "/docs/", "public-app.share.example", &[], "").await;
    assert_eq!(docs.status, 200);
    assert_eq!(docs.body, std::str::from_utf8(docs_html).unwrap());

    let spa_trailing = send_http(
        addr,
        "GET",
        "/dashboard/",
        "public-app.share.example",
        &[],
        "",
    )
    .await;
    assert_eq!(spa_trailing.status, 200);
    assert_eq!(spa_trailing.body, std::str::from_utf8(pub_html).unwrap());

    assert_eq!(
        send_http(
            addr,
            "GET",
            "/%2e%2e/index.html",
            "public-app.share.example",
            &[],
            "",
        )
        .await
        .status,
        404
    );

    // SPA fallback on extensionless route, 404 on missing static asset
    assert_eq!(
        send_http(
            addr,
            "GET",
            "/nested/route",
            "public-app.share.example",
            &[],
            ""
        )
        .await
        .status,
        200
    );
    assert_eq!(
        send_http(
            addr,
            "GET",
            "/missing.js",
            "public-app.share.example",
            &[("Accept", "*/*")],
            "",
        )
        .await
        .status,
        404
    );

    // Password gate: 401 + escaped HTML form before unlock
    let gated = send_http(addr, "GET", "/", "secret-app.share.example", &[], "").await;
    assert_eq!(gated.status, 401);
    assert!(gated.body.contains("Secret &lt;App&gt;"));
    assert!(gated.body.contains("action=\"/__axome_unlock\""));
    assert_eq!(gated.header("cache-control"), Some("private, no-store"));
    assert_eq!(
        gated.header("x-robots-tag"),
        Some("noindex, nofollow, noarchive")
    );

    // Unlock with trusted X-Forwarded-Proto: http, https (rightmost) -> Secure cookie
    let unlocked = send_http(
        addr,
        "POST",
        "/__axome_unlock",
        "secret-app.share.example",
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("X-Forwarded-Proto", "http, https"),
            ("X-Forwarded-For", "198.51.100.10"),
        ],
        "password=correct-horse",
    )
    .await;
    assert_eq!(unlocked.status, 303);
    let set_cookie = unlocked.header("set-cookie").unwrap();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Secure"));
    assert!(set_cookie.contains("Path=/"));
    assert!(!set_cookie.contains("Domain="));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_owned();

    // Authenticated GET works and sends SelfContained CSP + private no-store
    let authed = send_http(
        addr,
        "GET",
        "/",
        "secret-app.share.example",
        &[("Cookie", &cookie_pair)],
        "",
    )
    .await;
    assert_eq!(authed.status, 200);
    assert_eq!(authed.body, std::str::from_utf8(secret_html).unwrap());
    assert_eq!(authed.header("cache-control"), Some("private, no-store"));
    assert!(authed
        .header("content-security-policy")
        .unwrap()
        .contains("connect-src 'none'"));

    // Rename secret-app -> moved-app and reuse secret-app slug: old cookie must NOT unlock new artifact!
    store
        .update_metadata(UpdateMetadataInput {
            id: "secret-app".into(),
            title: None,
            new_slug: Some("moved-app".into()),
            expiry: None,
            lock_csp_self_contained: false,
        })
        .unwrap();
    publish_files(
        &store,
        None,
        Some("secret-app"),
        "New Secret",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days30),
        Some("correct-horse"),
        vec![("index.html", b"<h1>Different Owner</h1>", "text/html", true)],
    )
    .unwrap();
    let reused_denied = send_http(
        addr,
        "GET",
        "/",
        "secret-app.share.example",
        &[("Cookie", &cookie_pair)],
        "",
    )
    .await;
    assert_eq!(reused_denied.status, 401);

    // Rotating the password immediately invalidates existing cookie
    let unlocked2 = send_http(
        addr,
        "POST",
        "/__axome_unlock",
        "secret-app.share.example",
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("X-Forwarded-For", "198.51.100.11"),
        ],
        "password=correct-horse",
    )
    .await;
    assert_eq!(unlocked2.status, 303);
    let cookie2 = unlocked2
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    store
        .set_password("secret-app", Some("new-password"))
        .unwrap();
    let invalidated = send_http(
        addr,
        "GET",
        "/",
        "secret-app.share.example",
        &[("Cookie", &cookie2)],
        "",
    )
    .await;
    assert_eq!(invalidated.status, 401);

    // Rate limiting: 3 allowed attempts (limit=3), 4th returns 429 (isolated by X-Forwarded-For)
    for _ in 0..3 {
        let r = send_http(
            addr,
            "POST",
            "/__axome_unlock",
            "secret-app.share.example",
            &[
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("X-Forwarded-For", "203.0.113.7"),
            ],
            "password=wrong",
        )
        .await;
        assert_eq!(r.status, 401);
    }
    let limited = send_http(
        addr,
        "POST",
        "/__axome_unlock",
        "secret-app.share.example",
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("X-Forwarded-For", "203.0.113.7"),
        ],
        "password=wrong",
    )
    .await;
    assert_eq!(limited.status, 429);

    // Untrusted proxy ignores spoofed X-Forwarded-Proto & X-Forwarded-For
    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.99"));
    let untrusted_peer: IpAddr = "198.51.100.5".parse().unwrap();
    let (is_https, visitor) =
        resolve_client_context(untrusted_peer, &headers, &["127.0.0.1/8".parse().unwrap()]);
    assert!(!is_https);
    assert_eq!(visitor, untrusted_peer);

    server.abort();
}

#[test]
fn expiry_and_gc_sweep_unreferenced_blobs() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ShareStore::open(
        tmp.path(),
        "share.example".into(),
        ShareLimitsConfig::default(),
    )
    .unwrap();

    let payload = b"ephemeral blob content";
    let hash = blake3::hash(payload).to_hex().to_string();
    publish_files(
        &store,
        None,
        Some("ephemeral"),
        "Ephemeral",
        ArtifactCsp::SelfContained,
        false,
        Some(ArtifactExpiry::Days7),
        None,
        vec![("index.html", payload, "text/html", true)],
    )
    .unwrap();
    let blob_file = tmp.path().join("blobs").join(&hash[..2]).join(&hash);
    assert!(blob_file.is_file());

    // Force expiration in the past
    let conn = Connection::open(tmp.path().join("share.db")).unwrap();
    conn.execute(
        "UPDATE artifacts SET expires_at = '2020-01-01T00:00:00Z' WHERE id = 'ephemeral'",
        [],
    )
    .unwrap();
    drop(conn);

    // Expired artifact immediately hidden from lookups/list
    assert!(store.list().unwrap().is_empty());
    assert!(store.lookup_for_http("ephemeral").unwrap().is_none());

    // GC deletes artifact row and sweeps blob file
    let report = store.gc().unwrap();
    assert_eq!(report.expired_artifacts, 1);
    assert_eq!(report.removed_blobs, 1);
    assert!(!blob_file.exists());
}

#[test]
fn cli_runs_with_explicit_dirs_when_home_is_unset() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_dir = tmp.path().join("cfg");
    let data_dir = tmp.path().join("data");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_axome-share"))
        .env_clear()
        .arg("--config-dir")
        .arg(&cfg_dir)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("list")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "expected exit 0 with unset HOME, stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("No active artifacts."));
    assert!(
        !data_dir.join("cookie.key").exists(),
        "axome-share list must not create data_dir/cookie.key"
    );
}

#[tokio::test]
async fn iroh_control_plane_pairing_auth_and_end_to_end_publish() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = ShareDirs::under(tmp.path());
    let config = ShareConfig {
        base_domain: "share.local".into(),
        http_listen: "127.0.0.1:0".parse().unwrap(),
        listen: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let daemon = start_daemon(dirs, config).await.unwrap();
    let host_addrs: Vec<_> = daemon
        .iroh_addrs()
        .iter()
        .map(|s| TransportAddr::Ip(s.parse().unwrap()))
        .collect();
    let target = EndpointAddr::from_parts(daemon.machine_id(), host_addrs);

    // Unauthorized peer is rejected on List
    let stranger = Identity::create(&tmp.path().join("stranger.pem")).unwrap();
    let (stranger_ep, stranger_conn) = connect_share_client(&stranger, target.clone()).await;
    let reply = iroh_call(&stranger_conn, &ShareControlRequest::List).await;
    assert!(matches!(
        reply,
        ShareControlReply::Error(WireError::Unauthorized { .. })
    ));

    // Issue single-use pairing link and pair
    let pair_link_str = daemon.create_pair_link(Some("127.0.0.1")).unwrap();
    let pair_link: PairLink = pair_link_str.parse().unwrap();
    assert!(matches!(
        &pair_link.kind,
        PairKind::Share { base_domain, .. } if base_domain == "share.local"
    ));

    let publisher = Identity::create(&tmp.path().join("publisher.pem")).unwrap();
    let (pub_ep, pub_conn) = connect_share_client(&publisher, target.clone()).await;
    let paired = iroh_call(
        &pub_conn,
        &ShareControlRequest::Pair {
            token: pair_link.token.clone(),
            name: "dev-laptop".into(),
            coordinator: None,
        },
    )
    .await;
    assert_eq!(paired, ShareControlReply::Paired);

    // Reusing consumed token fails
    let reuse = iroh_call(
        &stranger_conn,
        &ShareControlRequest::Pair {
            token: pair_link.token,
            name: "attacker".into(),
            coordinator: None,
        },
    )
    .await;
    assert!(matches!(
        reuse,
        ShareControlReply::Error(WireError::Unauthorized { .. })
    ));

    // Paired peer performs 3-step publish over real loopback iroh using raw binary framing
    let html = b"<h1>Hello from iroh</h1>";
    let css = b"body { margin: 0; }";
    let html_hash = blake3::hash(html).to_hex().to_string();
    let css_hash = blake3::hash(css).to_hex().to_string();
    let plan = match iroh_call(
        &pub_conn,
        &ShareControlRequest::PublishBegin {
            existing_id: None,
            custom_slug: Some("iroh-demo".into()),
            title: "Iroh Demo".into(),
            note: Some("v1".into()),
            csp: ArtifactCsp::SelfContained,
            spa_fallback: false,
            expiry: Some(ArtifactExpiry::Days7),
            password: None,
            project: Some("axome".into()),
            publisher_machine: "dev-laptop".into(),
            source_session_id: None,
            files: vec![
                make_entry("index.html", html, "text/html; charset=utf-8", true),
                make_entry("style.css", css, "text/css", false),
            ],
        },
    )
    .await
    {
        ShareControlReply::PublishPlan(plan) => plan,
        other => panic!("expected PublishPlan, got {other:?}"),
    };
    assert_eq!(plan.missing_hashes.len(), 2);

    let up_html = iroh_upload_blob(&pub_conn, &plan.upload_id, &html_hash, html).await;
    assert_eq!(up_html, ShareControlReply::BlobUploaded);
    let up_css = iroh_upload_blob(&pub_conn, &plan.upload_id, &css_hash, css).await;
    assert_eq!(up_css, ShareControlReply::BlobUploaded);

    let published = match iroh_call(
        &pub_conn,
        &ShareControlRequest::PublishCommit {
            upload_id: plan.upload_id,
        },
    )
    .await
    {
        ShareControlReply::Artifact(detail) => detail,
        other => panic!("expected Artifact, got {other:?}"),
    };
    assert_eq!(published.summary.id, "iroh-demo");
    assert_eq!(published.summary.host_id, daemon.machine_id().to_string());

    // ReadFile raw binary framing
    {
        let (mut send, mut recv) = pub_conn.open_bi().await.unwrap();
        write_frame_with_limit(
            &mut send,
            &ShareControlRequest::ReadFile {
                id: "iroh-demo".into(),
                path: "index.html".into(),
            },
            MAX_FRAME_BYTES,
        )
        .await
        .unwrap();
        send.finish().unwrap();
        match read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES)
            .await
            .unwrap()
        {
            ShareControlReply::File { file } => {
                assert_eq!(file.path, "index.html");
                assert_eq!(file.size, html.len() as u64);
                let raw = read_raw_frame_with_limit(&mut recv, MAX_FRAME_BYTES)
                    .await
                    .unwrap();
                assert_eq!(raw.as_ref(), html);
            }
            other => panic!("expected File, got {other:?}"),
        }
    }

    // PullBundle raw binary framing
    {
        let (mut send, mut recv) = pub_conn.open_bi().await.unwrap();
        write_frame_with_limit(
            &mut send,
            &ShareControlRequest::PullBundle {
                id: "iroh-demo".into(),
            },
            MAX_FRAME_BYTES,
        )
        .await
        .unwrap();
        send.finish().unwrap();
        match read_frame_with_limit::<ShareControlReply>(&mut recv, MAX_FRAME_BYTES)
            .await
            .unwrap()
        {
            ShareControlReply::Bundle { files } => {
                assert_eq!(files.len(), 2);
                assert_eq!(files[0].path, "index.html");
                assert_eq!(files[1].path, "style.css");
                let b0 = read_raw_frame_with_limit(&mut recv, MAX_FRAME_BYTES)
                    .await
                    .unwrap();
                let b1 = read_raw_frame_with_limit(&mut recv, MAX_FRAME_BYTES)
                    .await
                    .unwrap();
                assert_eq!(b0.as_ref(), html);
                assert_eq!(b1.as_ref(), css);
            }
            other => panic!("expected Bundle, got {other:?}"),
        }
    }

    // Immediately served over daemon's HTTP server
    let http_resp = send_http(
        daemon.http_addr(),
        "GET",
        "/",
        "iroh-demo.share.local",
        &[],
        "",
    )
    .await;
    assert_eq!(http_resp.status, 200);
    assert_eq!(http_resp.body, "<h1>Hello from iroh</h1>");

    // List, Inspect, Status, Revoke
    match iroh_call(&pub_conn, &ShareControlRequest::Status).await {
        ShareControlReply::Status(st) => {
            assert_eq!(st.active_artifacts, 1);
            assert_eq!(st.used_bytes, (html.len() + css.len()) as u64);
        }
        other => panic!("expected Status, got {other:?}"),
    }
    match iroh_call(&pub_conn, &ShareControlRequest::List).await {
        ShareControlReply::List(items) => assert_eq!(items.len(), 1),
        other => panic!("expected List, got {other:?}"),
    }
    assert_eq!(
        iroh_call(
            &pub_conn,
            &ShareControlRequest::Revoke {
                id: "iroh-demo".into()
            },
        )
        .await,
        ShareControlReply::Revoked
    );
    assert_eq!(
        send_http(
            daemon.http_addr(),
            "GET",
            "/",
            "iroh-demo.share.local",
            &[],
            ""
        )
        .await
        .status,
        404
    );

    stranger_ep.close().await;
    pub_ep.close().await;
    daemon.shutdown().await;
}
