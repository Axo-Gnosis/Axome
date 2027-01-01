use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use ::axo::schemes::{Scheme, SchemeContext, SchemeUrl, Target};
use ::axo::{ToolPolicy, ToolScope};
use async_trait::async_trait;
use axo_agent::{BeforeToolCallContext, ToolCallDecision};
use axo_ai::ToolCall;
use axome_protocol::browser_kit;
use axome_protocol::settings::{SecretPolicy, ShareSettings};
use axome_protocol::share::{
    valid_artifact_slug, validate_artifact_rel_path, ArtifactApproveInput, ArtifactAuditSeverity,
    ArtifactCsp, ArtifactDetail, ArtifactExpiry, ArtifactFileEntry, ArtifactSummary,
    ArtifactVersionInfo, ChatArtifactApproval, ShareHost, ShareHostSource, ShareHostStatus,
};
use parking_lot::Mutex;
use serde_json::{json, Map};
use tokio_util::sync::CancellationToken;

use super::approvals::{AutoApproveStore, PendingArtifactApprovals};
use super::backend::{
    ArtifactBundleFile, PublishBundleRequest, ShareBackend, UpdateArtifactRequest,
};
use super::scheme::ArtifactScheme;
use super::stage::{stage_source, StageLimits};
use super::tool::ArtifactPolicy;
use super::ShareService;
use crate::errors::ApiError;
use crate::services::browser_kit::BrowserThemeStore;
use crate::HostDirs;

fn make_temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("axome-share-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn dummy_approval(call_id: &str) -> ChatArtifactApproval {
    ChatArtifactApproval {
        call_id: call_id.into(),
        host_id: "host-1".into(),
        host_name: "Test".into(),
        base_domain: "share.example".into(),
        existing_id: None,
        next_version: 1,
        title: "Demo".into(),
        suggested_random_id: "abc123def456".into(),
        default_expiry: ArtifactExpiry::Days30,
        csp: ArtifactCsp::SelfContained,
        spa_fallback: false,
        files: Vec::new(),
        total_bytes: 0,
        audit: Default::default(),
        allow_auto_approve: true,
        auto_approve_default: false,
    }
}

#[test]
fn stage_bakes_axome_kit_and_leaves_plain_html_untouched() {
    let root = make_temp_root("bake");
    let cwd = root.join("repo");
    let local_dir = root.join("local");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&local_dir).unwrap();

    let kit_html = "<!doctype html><html><head><meta name=\"axome-kit\" content=\"1\"></head><body><div data-tabs></div></body></html>";
    fs::write(local_dir.join("mockup.html"), kit_html).unwrap();

    let plain_html = "<!doctype html><html><head><title>Plain</title></head><body>Hi</body></html>";
    fs::write(local_dir.join("plain.html"), plain_html).unwrap();

    let theme = browser_kit::default_theme_sync();
    let settings = ShareSettings::default();

    let staged_kit = stage_source(
        "local://mockup.html",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    assert_eq!(staged_kit.files.len(), 1);
    assert_eq!(staged_kit.files[0].entry.path, "index.html");
    assert!(staged_kit.files[0].entry.is_entry);
    assert!(!staged_kit.audit.has_escalation);
    assert_eq!(valid_artifact_slug(&staged_kit.suggested_random_id), Ok(()));
    let baked = String::from_utf8(staged_kit.files[0].bytes.clone()).unwrap();
    assert!(baked.contains("<style data-axome-kit>"));
    assert!(baked.contains("html[data-theme=\"dark\"]"));
    assert!(baked.contains("html[data-theme=\"light\"]"));
    assert!(baked.contains("axomeWireTabs();"));
    assert!(baked.contains("data-axome-baked-toggle"));
    // BLAKE3 must match post-bake bytes.
    assert_eq!(
        staged_kit.files[0].entry.blake3,
        blake3::hash(&staged_kit.files[0].bytes)
            .to_hex()
            .to_string()
    );

    let staged_plain = stage_source(
        "local://plain.html",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(staged_plain.files[0].bytes.clone()).unwrap(),
        plain_html
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stage_rejects_traversal_escaping_symlinks_env_and_git() {
    let root = make_temp_root("sec");
    let cwd = root.join("repo");
    let local_dir = root.join("local");
    let outside = root.join("secret.txt");
    fs::create_dir_all(cwd.join(".git")).unwrap();
    fs::create_dir_all(cwd.join("site")).unwrap();
    fs::create_dir_all(&local_dir).unwrap();
    fs::write(&outside, "top secret").unwrap();
    fs::write(cwd.join(".env"), "API_KEY=1").unwrap();
    fs::write(cwd.join(".git/config"), "[core]").unwrap();
    fs::write(cwd.join("site/index.html"), "<h1>ok</h1>").unwrap();
    fs::write(cwd.join("site/.env.local"), "SKIP=1").unwrap();
    fs::create_dir_all(cwd.join("site/.git")).unwrap();
    fs::write(cwd.join("site/.git/HEAD"), "ref: refs/heads/main").unwrap();
    fs::create_dir_all(cwd.join("site/node_modules/pkg")).unwrap();
    fs::write(cwd.join("site/node_modules/pkg/index.js"), "skip").unwrap();
    fs::create_dir_all(cwd.join("site/target")).unwrap();
    fs::write(cwd.join("site/target/out"), "skip").unwrap();

    let theme = browser_kit::default_theme_sync();
    let settings = ShareSettings::default();

    assert!(stage_source(
        "../secret.txt",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .is_err());
    assert!(stage_source(
        "local://../secret.txt",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .is_err());
    assert!(stage_source(
        ".env",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .is_err());
    assert!(stage_source(
        ".git/config",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .is_err());
    assert!(validate_artifact_rel_path("__axome_unlock/login").is_err());

    // Directory walk skips .env*, .git/, node_modules/, target/.
    let staged_dir = stage_source(
        "site",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    let paths: Vec<&str> = staged_dir
        .files
        .iter()
        .map(|f| f.entry.path.as_str())
        .collect();
    assert_eq!(paths, vec!["index.html"]);
    // Workspace source outside local/ must escalate.
    assert!(staged_dir.audit.has_escalation);
    assert!(staged_dir
        .audit
        .escalation_reasons
        .iter()
        .any(|r| r.contains("outside session local://")));

    #[cfg(unix)]
    {
        let link_single = local_dir.join("escape.html");
        std::os::unix::fs::symlink(&outside, &link_single).unwrap();
        assert!(stage_source(
            "local://escape.html",
            &local_dir,
            &cwd,
            &ArtifactCsp::SelfContained,
            &settings,
            &theme,
            StageLimits::default(),
        )
        .is_err());

        let link_in_dir = cwd.join("site/bad_link.txt");
        std::os::unix::fs::symlink(&outside, &link_in_dir).unwrap();
        assert!(stage_source(
            "site",
            &local_dir,
            &cwd,
            &ArtifactCsp::SelfContained,
            &settings,
            &theme,
            StageLimits::default(),
        )
        .is_err());
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stage_scrubs_cwd_and_home_paths() {
    let root = make_temp_root("scrub");
    let cwd = root.join("project");
    let local_dir = root.join("local");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&local_dir).unwrap();

    let home = std::env::var("HOME").unwrap_or_default();
    let content = format!(
        "repo={} and home={}",
        cwd.display(),
        if home.is_empty() {
            "/nonexistent-home"
        } else {
            &home
        }
    );
    fs::write(local_dir.join("note.txt"), &content).unwrap();

    let mut settings = ShareSettings::default();
    settings.scrub_local_paths = true;
    let theme = browser_kit::default_theme_sync();
    let staged = stage_source(
        "local://note.txt",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    let out = String::from_utf8(staged.files[0].bytes.clone()).unwrap();
    assert!(out.contains("repo=<project>"), "got: {out}");
    assert!(
        !out.contains(&cwd.to_string_lossy().to_string()),
        "got: {out}"
    );
    if !home.is_empty() && home != "/" {
        assert!(out.contains("home=~"), "got: {out}");
        assert!(staged.audit.scrubbed_paths >= 2);
    } else {
        assert!(staged.audit.scrubbed_paths >= 1);
    }
    assert_eq!(
        staged.files[0].entry.blake3,
        blake3::hash(&staged.files[0].bytes).to_hex().to_string()
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn secret_scanner_escalates_and_respects_policy_and_overrides_auto_approve() {
    let root = make_temp_root("secrets");
    let cwd = root.join("repo");
    let local_dir = root.join("local");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&local_dir).unwrap();

    let sample_jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    let body = format!(
        "k1=sk-ant-api03-abcdefghijklmnop\n\
         k2=ghp_1234567890abcdef\n\
         k3=AKIAIOSFODNN7EXAMPLE\n\
         k4=-----BEGIN RSA PRIVATE KEY-----\n\
         k5={sample_jwt}\n\
         Authorization: Bearer abcdefghijklmnopqrstuvwxyz123456\n"
    );
    fs::write(local_dir.join("leak.txt"), body).unwrap();
    fs::write(
        local_dir.join(".npmrc"),
        "//registry.npmjs.org/:_authToken=x",
    )
    .unwrap();

    let theme = browser_kit::default_theme_sync();
    let warn_settings = ShareSettings {
        secret_policy: SecretPolicy::WarnConfirm,
        ..ShareSettings::default()
    };
    let staged_warn = stage_source(
        "local://leak.txt",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &warn_settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    assert!(staged_warn.audit.has_escalation);
    assert!(staged_warn.audit.findings.len() >= 6);
    assert!(staged_warn
        .audit
        .findings
        .iter()
        .all(|f| f.severity == ArtifactAuditSeverity::Warning));

    let block_settings = ShareSettings {
        secret_policy: SecretPolicy::HardBlock,
        ..ShareSettings::default()
    };
    let staged_block = stage_source(
        "local://.npmrc",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &block_settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    assert!(staged_block.audit.has_escalation);
    assert!(staged_block
        .audit
        .findings
        .iter()
        .all(|f| f.severity == ArtifactAuditSeverity::Block));

    // External CSP also escalates.
    fs::write(local_dir.join("clean.html"), "<p>ok</p>").unwrap();
    let staged_csp = stage_source(
        "local://clean.html",
        &local_dir,
        &cwd,
        &ArtifactCsp::External {
            connect_src: vec!["https://api.example".into()],
            img_src: vec![],
            script_src: vec![],
        },
        &warn_settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    assert!(staged_csp.audit.has_escalation);

    // AutoApproveStore is overridden when audit.has_escalation is true.
    let store = AutoApproveStore::new();
    store.set("sess-1", "demo", true);
    assert!(store.is_enabled("sess-1", "demo"));
    let can_auto_approve = store.is_enabled("sess-1", "demo") && !staged_warn.audit.has_escalation;
    assert!(!can_auto_approve);
    store.clear_session("sess-1");
    assert!(!store.is_enabled("sess-1", "demo"));

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn withdraw_guard_removes_pending_approval_on_drop() {
    let approvals = Arc::new(PendingArtifactApprovals::new());
    let changes = Arc::new(AtomicUsize::new(0));
    let changes_cb = Arc::clone(&changes);
    approvals.bind_notifier(Arc::new(move |_| {
        changes_cb.fetch_add(1, Ordering::SeqCst);
    }));

    let (_rx, guard) = approvals.register("s1".into(), "c1".into(), dummy_approval("c1"));
    assert_eq!(approvals.pending_for_session("s1").len(), 1);
    assert_eq!(changes.load(Ordering::SeqCst), 1);

    drop(guard);
    assert!(approvals.pending_for_session("s1").is_empty());
    assert_eq!(changes.load(Ordering::SeqCst), 2);
    assert!(approvals
        .approve(
            "s1",
            "c1",
            ArtifactApproveInput {
                custom_slug: None,
                expiry: ArtifactExpiry::Days30,
                password: None,
                auto_approve: false,
            }
        )
        .await
        .is_err());
}

#[tokio::test]
async fn artifact_policy_blocks_subagent_publish_but_allows_root_and_pull() {
    let policy = ArtifactPolicy;
    let cancel = CancellationToken::new();

    let scope = |depth: u32| ToolScope {
        session_id: "s1".into(),
        depth,
        agent: None,
        mode: None,
        bash: ::axo::BashAccess::Full,
        writes: None,
    };

    let ctx = axo_agent::AgentContext {
        messages: Vec::new(),
        tools: Vec::new(),
        deferred: Vec::new(),
    };
    let mut publish_args = Map::new();
    publish_args.insert("action".into(), json!("publish"));
    let publish_call = ToolCall {
        id: "c1".into(),
        name: "artifact".into(),
        arguments: publish_args,
        arguments_error: None,
        thought_signature: None,
    };

    let mut pull_args = Map::new();
    pull_args.insert("action".into(), json!("pull"));
    let pull_call = ToolCall {
        id: "c2".into(),
        name: "artifact".into(),
        arguments: pull_args,
        arguments_error: None,
        thought_signature: None,
    };

    let sub_publish = policy
        .before_tool_call(
            &scope(1),
            BeforeToolCallContext {
                assistant_message: None,
                tool_call: &publish_call,
                context: &ctx,
                parent: None,
            },
            &cancel,
        )
        .await
        .unwrap();
    assert!(matches!(sub_publish, ToolCallDecision::Block { .. }));

    let root_publish = policy
        .before_tool_call(
            &scope(0),
            BeforeToolCallContext {
                assistant_message: None,
                tool_call: &publish_call,
                context: &ctx,
                parent: None,
            },
            &cancel,
        )
        .await
        .unwrap();
    assert!(matches!(root_publish, ToolCallDecision::Allow));

    let sub_pull = policy
        .before_tool_call(
            &scope(1),
            BeforeToolCallContext {
                assistant_message: None,
                tool_call: &pull_call,
                context: &ctx,
                parent: None,
            },
            &cancel,
        )
        .await
        .unwrap();
    assert!(matches!(sub_pull, ToolCallDecision::Allow));
}

struct MockShareBackend {
    host: ShareHost,
    artifacts: Mutex<HashMap<String, (ArtifactDetail, Vec<ArtifactBundleFile>)>>,
}

#[async_trait]
impl ShareBackend for MockShareBackend {
    fn has_hosts(&self) -> bool {
        true
    }
    async fn hosts(&self) -> Result<Vec<ShareHost>, ApiError> {
        Ok(vec![self.host.clone()])
    }
    async fn hosts_status(&self) -> Result<Vec<ShareHostStatus>, ApiError> {
        Ok(vec![ShareHostStatus {
            id: self.host.id.clone(),
            connected: true,
            route: None,
            error: None,
            active_artifacts: self.artifacts.lock().len() as u32,
            used_bytes: 0,
            limits: None,
        }])
    }
    async fn host_test(&self, _host_id: &str) -> Result<ShareHostStatus, ApiError> {
        Ok(self.hosts_status().await?.pop().unwrap())
    }
    async fn list_artifacts(
        &self,
        _host_id: Option<&str>,
    ) -> Result<Vec<ArtifactSummary>, ApiError> {
        Ok(self
            .artifacts
            .lock()
            .values()
            .map(|(d, _)| d.summary.clone())
            .collect())
    }
    async fn inspect_artifact(&self, _host_id: &str, id: &str) -> Result<ArtifactDetail, ApiError> {
        self.artifacts
            .lock()
            .get(id)
            .map(|(d, _)| d.clone())
            .ok_or_else(|| ApiError::NotFound(id.into()))
    }
    async fn read_artifact_file(
        &self,
        _host_id: &str,
        id: &str,
        path: &str,
    ) -> Result<ArtifactBundleFile, ApiError> {
        self.artifacts
            .lock()
            .get(id)
            .and_then(|(_, files)| files.iter().find(|f| f.path == path).cloned())
            .ok_or_else(|| ApiError::NotFound(format!("{id}/{path}")))
    }
    async fn pull_bundle(
        &self,
        _host_id: &str,
        id: &str,
    ) -> Result<Vec<ArtifactBundleFile>, ApiError> {
        self.artifacts
            .lock()
            .get(id)
            .map(|(_, files)| files.clone())
            .ok_or_else(|| ApiError::NotFound(id.into()))
    }
    async fn publish_bundle(
        &self,
        _host_id: &str,
        _req: PublishBundleRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(ApiError::Internal("unused".into()))
    }
    async fn update_metadata(
        &self,
        _host_id: &str,
        _id: &str,
        _req: UpdateArtifactRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(ApiError::Internal("unused".into()))
    }
    async fn set_password(
        &self,
        _host_id: &str,
        _id: &str,
        _password: Option<String>,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(ApiError::Internal("unused".into()))
    }
    async fn set_active_version(
        &self,
        _host_id: &str,
        _id: &str,
        _version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(ApiError::Internal("unused".into()))
    }
    async fn drop_version(
        &self,
        _host_id: &str,
        _id: &str,
        _version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(ApiError::Internal("unused".into()))
    }
    async fn revoke(&self, _host_id: &str, _id: &str) -> Result<(), ApiError> {
        Ok(())
    }
    async fn revoke_all(&self, _host_id: &str) -> Result<u32, ApiError> {
        Ok(0)
    }
}

#[tokio::test]
async fn artifact_scheme_lists_inspects_and_caches_read_only_files() {
    let root = make_temp_root("scheme");
    let backend = Arc::new(MockShareBackend {
        host: ShareHost {
            id: "host1".into(),
            name: "Local Share".into(),
            base_domain: "share.local".into(),
            addresses: vec![],
            source: ShareHostSource::Direct,
            is_default: true,
            declared: false,
        },
        artifacts: Mutex::new(HashMap::from([(
            "demo".into(),
            (
                ArtifactDetail {
                    summary: ArtifactSummary {
                        host_id: "host1".into(),
                        id: "demo".into(),
                        title: "Demo App".into(),
                        url: "https://demo.share.local".into(),
                        custom_slug: true,
                        csp: ArtifactCsp::SelfContained,
                        expiry: ArtifactExpiry::Days30,
                        password_protected: false,
                        active_version: 2,
                        total_bytes: 11,
                        file_count: 1,
                        project: None,
                        publisher_machine: "dev".into(),
                        source_session_id: None,
                        created_at: "2026-12-31T00:00:00Z".into(),
                        updated_at: "2026-12-31T00:00:00Z".into(),
                        expires_at: None,
                    },
                    spa_fallback: false,
                    files: vec![ArtifactFileEntry {
                        path: "index.html".into(),
                        blake3: "deadbeef".into(),
                        size: 11,
                        content_type: "text/html; charset=utf-8".into(),
                        is_entry: true,
                    }],
                    versions: vec![ArtifactVersionInfo {
                        version: 2,
                        note: None,
                        total_bytes: 11,
                        delta_bytes: 11,
                        file_count: 1,
                        created_at: "2026-12-31T00:00:00Z".into(),
                    }],
                    retention_limit: None,
                },
                vec![ArtifactBundleFile {
                    path: "index.html".into(),
                    content_type: "text/html; charset=utf-8".into(),
                    bytes: b"<h1>Hi</h1>".to_vec(),
                }],
            ),
        )])),
    });

    let share = Arc::new(ShareService::new(
        backend,
        HostDirs::under(&root),
        Arc::new(BrowserThemeStore::new()),
        Arc::new(|_| Ok(())),
    ));
    let scheme = ArtifactScheme::new(Arc::clone(&share));
    let cx = SchemeContext {
        session_id: "s1".into(),
        session_dir: root.join("sess"),
        cwd: root.clone(),
    };

    let list_url = SchemeUrl {
        scheme: "artifact".into(),
        path: "".into(),
    };
    assert_eq!(
        scheme.resolve(&list_url, &cx).await.unwrap(),
        Target::Virtual
    );
    let list_text = scheme.read(&list_url, &cx).await.unwrap();
    assert!(list_text.contains("demo"));
    assert!(list_text.contains("Demo App"));

    let detail_url = SchemeUrl {
        scheme: "artifact".into(),
        path: "demo".into(),
    };
    assert_eq!(
        scheme.resolve(&detail_url, &cx).await.unwrap(),
        Target::Virtual
    );
    let detail_text = scheme.read(&detail_url, &cx).await.unwrap();
    assert!(detail_text.contains("index.html"));

    let file_url = SchemeUrl {
        scheme: "artifact".into(),
        path: "demo/index.html".into(),
    };
    match scheme.resolve(&file_url, &cx).await.unwrap() {
        Target::File { path, writable } => {
            assert!(!writable);
            assert!(
                path.to_string_lossy()
                    .contains("artifacts/host1/de/deadbeef.html"),
                "unexpected cache path: {}",
                path.display()
            );
            assert_eq!(fs::read(&path).unwrap(), b"<h1>Hi</h1>");
        }
        Target::Virtual => panic!("expected Target::File"),
    }

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn approval_slot_blocks_duplicate_click_and_rearms_for_slug_retry() {
    use super::approvals::ApprovalOutcome;

    let approvals = Arc::new(PendingArtifactApprovals::new());
    let changes = Arc::new(AtomicUsize::new(0));
    let changes_cb = Arc::clone(&changes);
    approvals.bind_notifier(Arc::new(move |_| {
        changes_cb.fetch_add(1, Ordering::SeqCst);
    }));

    let (rx1, mut guard) = approvals.register("s1".into(), "c1".into(), dummy_approval("c1"));
    assert_eq!(changes.load(Ordering::SeqCst), 1);

    let input = |slug: &str| ArtifactApproveInput {
        custom_slug: Some(slug.into()),
        expiry: ArtifactExpiry::Days30,
        password: None,
        auto_approve: false,
    };

    let approvals_task = Arc::clone(&approvals);
    let first = tokio::spawn(async move {
        approvals_task
            .approve("s1", "c1", input("taken-slug"))
            .await
    });

    let outcome1 = rx1.await.unwrap();
    // Duplicate click while publishing must be rejected.
    let dup = approvals.approve("s1", "c1", input("other-slug")).await;
    assert!(matches!(dup, Err(ApiError::InvalidArgument(_))));
    // Card remains visible while publishing.
    assert_eq!(approvals.pending_for_session("s1").len(), 1);

    let ApprovalOutcome::Approve { reply_tx, .. } = outcome1 else {
        panic!("expected Approve");
    };
    let rx2 = approvals.rearm("s1", "c1").expect("slot must rearm");
    let _ = reply_tx.send(Err(ApiError::ShareSlugTaken {
        slug: "taken-slug".into(),
        message: "already in use".into(),
    }));
    assert!(matches!(
        first.await.unwrap(),
        Err(ApiError::ShareSlugTaken { ref slug, .. }) if slug == "taken-slug"
    ));
    assert_eq!(changes.load(Ordering::SeqCst), 1);

    let approvals_task = Arc::clone(&approvals);
    let second = tokio::spawn(async move {
        approvals_task
            .approve("s1", "c1", input("fresh-slug"))
            .await
    });
    let ApprovalOutcome::Approve { reply_tx, .. } = rx2.await.unwrap() else {
        panic!("expected second Approve");
    };
    guard.disarm();
    approvals.finish("s1", "c1");
    let _ = reply_tx.send(Ok(()));
    assert!(second.await.unwrap().is_ok());
    assert!(approvals.pending_for_session("s1").is_empty());
    assert_eq!(changes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn approve_and_decline_notify_when_receiver_cancelled() {
    // Cancelled receiver on approve must remove slot and notify.
    let approvals = Arc::new(PendingArtifactApprovals::new());
    let changes = Arc::new(AtomicUsize::new(0));
    let changes_cb = Arc::clone(&changes);
    approvals.bind_notifier(Arc::new(move |_| {
        changes_cb.fetch_add(1, Ordering::SeqCst);
    }));
    let (rx, mut guard) = approvals.register("s1".into(), "c1".into(), dummy_approval("c1"));
    assert_eq!(changes.load(Ordering::SeqCst), 1);
    drop(rx);
    let err = approvals
        .approve(
            "s1",
            "c1",
            ArtifactApproveInput {
                custom_slug: None,
                expiry: ArtifactExpiry::Days30,
                password: None,
                auto_approve: false,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::InvalidArgument(_)), "got {err:?}");
    assert!(approvals.pending_for_session("s1").is_empty());
    assert_eq!(changes.load(Ordering::SeqCst), 2);
    guard.disarm();

    // Cancelled receiver on decline must also remove slot and notify.
    let (rx, mut guard) = approvals.register("s1".into(), "c2".into(), dummy_approval("c2"));
    assert_eq!(changes.load(Ordering::SeqCst), 3);
    drop(rx);
    let err = approvals.decline("s1", "c2", None).unwrap_err();
    assert!(matches!(err, ApiError::InvalidArgument(_)), "got {err:?}");
    assert!(approvals.pending_for_session("s1").is_empty());
    assert_eq!(changes.load(Ordering::SeqCst), 4);
    guard.disarm();
}

#[test]
fn d1_secret_scan_decoupled_from_path_scrub_and_skips_binary() {
    let root = make_temp_root("d1-audit");
    let cwd = root.join("project");
    let local_dir = root.join("local");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&local_dir).unwrap();

    let theme = browser_kit::default_theme_sync();
    let settings = ShareSettings {
        scrub_local_paths: true,
        secret_policy: SecretPolicy::WarnConfirm,
        ..ShareSettings::default()
    };

    // (a) Secrets in .toml, .yaml, and .sh are caught without scrubbing their paths.
    for (name, ext_content) in [
        (
            "config.toml",
            format!(
                "path = \"{}\"\ntoken = \"sk-ant-api03-abcdefghijklmnop\"\n",
                cwd.display()
            ),
        ),
        (
            "config.yaml",
            format!("path: {}\ntoken: ghp_1234567890abcdef\n", cwd.display()),
        ),
        (
            "deploy.sh",
            format!("DIR={}\nKEY=AKIAIOSFODNN7EXAMPLE\n", cwd.display()),
        ),
    ] {
        fs::write(local_dir.join(name), &ext_content).unwrap();
        let staged = stage_source(
            &format!("local://{name}"),
            &local_dir,
            &cwd,
            &ArtifactCsp::SelfContained,
            &settings,
            &theme,
            StageLimits::default(),
        )
        .unwrap();
        assert!(
            !staged.audit.findings.is_empty(),
            "expected secret finding in {name}"
        );
        assert!(staged.audit.has_escalation, "expected escalation in {name}");
        assert_eq!(
            staged.audit.scrubbed_paths, 0,
            "non-web text file {name} must not have paths scrubbed"
        );
        assert_eq!(
            staged.files[0].bytes,
            ext_content.as_bytes(),
            "non-web text file {name} bytes must not be mutated"
        );
    }

    // (b) An ASCII secret preceded by invalid UTF-8 bytes in a .js file is still caught.
    let mut bad_utf8_js = vec![0xFF, 0xFE, 0x80];
    bad_utf8_js.extend_from_slice(b" const k = 'sk-ant-api03-abcdefghijklmnop';");
    fs::write(local_dir.join("bad.js"), &bad_utf8_js).unwrap();
    let staged_js = stage_source(
        "local://bad.js",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    assert!(
        staged_js
            .audit
            .findings
            .iter()
            .any(|f| f.kind == "anthropic_api_key"),
        "expected secret finding in invalid-UTF-8 .js: {:?}",
        staged_js.audit.findings
    );
    assert_eq!(staged_js.files[0].bytes, bad_utf8_js);

    // (c) A binary file containing NUL bytes is skipped.
    let mut bin_bytes = b"\x00\x01\x02 sk-ant-api03-abcdefghijklmnop \x00".to_vec();
    bin_bytes.extend_from_slice(b"AKIAIOSFODNN7EXAMPLE");
    fs::write(local_dir.join("data.bin"), &bin_bytes).unwrap();
    let staged_bin = stage_source(
        "local://data.bin",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits::default(),
    )
    .unwrap();
    assert!(
        staged_bin.audit.findings.is_empty(),
        "binary file with NUL bytes must be skipped: {:?}",
        staged_bin.audit.findings
    );
    assert!(!staged_bin.audit.has_escalation);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stage_handles_symlink_cycles_and_enforces_pre_read_limits() {
    let root = make_temp_root("limits");
    let cwd = root.join("repo");
    let local_dir = root.join("local");
    let site = local_dir.join("site");
    fs::create_dir_all(&site).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    fs::write(site.join("index.html"), "<h1>ok</h1>").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(&site, site.join("loop")).unwrap();

    let theme = browser_kit::default_theme_sync();
    let settings = ShareSettings::default();
    let staged = stage_source(
        "local://site",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits {
            max_artifact_bytes: 1024 * 1024,
            max_files_per_artifact: 10,
        },
    )
    .unwrap();
    assert_eq!(staged.files.len(), 1);

    // Pre-read byte limit rejects before reading oversized content.
    fs::write(site.join("big.bin"), vec![0u8; 64]).unwrap();
    let err = stage_source(
        "local://site",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits {
            max_artifact_bytes: 32,
            max_files_per_artifact: 10,
        },
    )
    .unwrap_err();
    assert!(matches!(err, ApiError::InvalidArgument(_)), "got {err:?}");

    // Pre-read file count limit rejects.
    let err = stage_source(
        "local://site",
        &local_dir,
        &cwd,
        &ArtifactCsp::SelfContained,
        &settings,
        &theme,
        StageLimits {
            max_artifact_bytes: 1024 * 1024,
            max_files_per_artifact: 1,
        },
    )
    .unwrap_err();
    assert!(matches!(err, ApiError::InvalidArgument(_)), "got {err:?}");

    let _ = fs::remove_dir_all(&root);
}
