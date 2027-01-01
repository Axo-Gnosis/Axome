//! `artifact` deferred tool and `ArtifactPolicy` for axo sessions.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ::axo::{HostTool, Target};
use async_trait::async_trait;
use axo_agent::{
    BeforeToolCallContext, Tool, ToolCallDecision, ToolContext, ToolError, ToolOutput,
};
use axo_ai::UserBlock;
use axome_protocol::settings::{SecretPolicy, ShareSettings};
use axome_protocol::share::{
    validate_artifact_rel_path, ArtifactCsp, ArtifactDetail, ChatArtifactApproval,
    ChatArtifactPublishResult, ShareHost,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::approvals::ApprovalOutcome;
use super::backend::PublishBundleRequest;
use super::scheme::tool_error;
use super::stage::{self, SpilledPublish, StageLimits, StagedPublish};
use super::ShareService;
use crate::errors::ApiError;
use crate::services::settings_resolution::resolve_effective_settings_for_folder_path;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum ArtifactToolArgs {
    Pull {
        id: String,
        #[serde(default)]
        host: Option<String>,
    },
    Publish {
        source: String,
        title: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        note: Option<String>,
        #[serde(default = "default_csp")]
        csp: ArtifactCsp,
        #[serde(default, rename = "spaFallback")]
        spa_fallback: bool,
        #[serde(default)]
        host: Option<String>,
    },
}

fn default_csp() -> ArtifactCsp {
    ArtifactCsp::SelfContained
}

struct PublishMeta {
    target_host: ShareHost,
    settings: ShareSettings,
    title: String,
    existing_id: Option<String>,
    note: Option<String>,
    csp: ArtifactCsp,
    spa_fallback: bool,
    project: Option<String>,
}

struct ArtifactTool {
    share: Arc<ShareService>,
    tools: Arc<::axo::SessionTools>,
    session_id: String,
    cwd: PathBuf,
    fallback_local_dir: PathBuf,
    parameters: Value,
}

#[async_trait]
impl Tool for ArtifactTool {
    fn name(&self) -> &str {
        "artifact"
    }

    fn description(&self) -> &str {
        "Pull a published artifact bundle into local://artifacts/<id>/ for editing, or publish a file/directory (local://... or workspace path) to a configured axome-share host."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    async fn execute(&self, cx: ToolContext) -> Result<ToolOutput, ToolError> {
        let args: ArtifactToolArgs =
            serde_json::from_value(Value::Object(cx.call.arguments.clone()))
                .map_err(|err| ToolError(err.to_string()))?;
        match args {
            ArtifactToolArgs::Pull { id, host } => self.pull(&cx, id, host).await,
            ArtifactToolArgs::Publish {
                source,
                title,
                id,
                note,
                csp,
                spa_fallback,
                host,
            } => {
                let local_dir = self.resolve_local_dir(false).await?;
                self.publish(
                    cx,
                    local_dir,
                    source,
                    title,
                    id,
                    note,
                    csp,
                    spa_fallback,
                    host,
                )
                .await
            }
        }
    }
}

impl ArtifactTool {
    async fn resolve_local_dir(&self, require_writable: bool) -> Result<PathBuf, ToolError> {
        let schemes = &self.tools.schemes;
        let Some(url) = schemes.exact("local://") else {
            return if require_writable {
                Err(ToolError("local:// scheme is not available".into()))
            } else {
                Ok(self.fallback_local_dir.clone())
            };
        };
        match schemes.resolve(&url).await {
            Ok(Target::File { path, writable }) => {
                if require_writable && !writable {
                    return Err(ToolError("local:// is read-only".into()));
                }
                Ok(path)
            }
            Ok(Target::Virtual) => Err(ToolError("local:// is not a writable directory".into())),
            Err(err) => {
                if require_writable {
                    Err(err)
                } else {
                    Ok(self.fallback_local_dir.clone())
                }
            }
        }
    }

    async fn pull(
        &self,
        cx: &ToolContext,
        id: String,
        host: Option<String>,
    ) -> Result<ToolOutput, ToolError> {
        let id = validate_artifact_rel_path(&id)
            .map_err(ApiError::InvalidArgument)
            .map_err(tool_error)?;
        let local_dir = self.resolve_local_dir(true).await?;
        let (host_id, detail) = self
            .share
            .find_artifact(host.as_deref(), &id)
            .await
            .map_err(tool_error)?;
        let bundle = self
            .share
            .backend
            .pull_bundle(&host_id, &id)
            .await
            .map_err(tool_error)?;
        let mut validated = Vec::with_capacity(bundle.len());
        let mut keep_rel = HashSet::with_capacity(bundle.len());
        for file in bundle {
            let rel = validate_artifact_rel_path(&file.path)
                .map_err(ApiError::InvalidArgument)
                .map_err(tool_error)?;
            keep_rel.insert(PathBuf::from(&rel));
            validated.push((rel, file.bytes));
        }

        // Remove stale files from earlier pulls of the same artifact id so deleted files
        // are not resurrected on subsequent republishes.
        let dest = local_dir.join("artifacts").join(&id);
        let dest_for_clean = dest.clone();
        let keep_for_clean = keep_rel;
        tokio::task::spawn_blocking(move || remove_stale_files(&dest_for_clean, &keep_for_clean))
            .await
            .map_err(|err| ToolError(err.to_string()))?
            .map_err(tool_error)?;

        let mut records = Vec::with_capacity(validated.len());
        let mut local_refs = Vec::with_capacity(validated.len());
        for (rel, bytes) in validated {
            let target_url = format!("local://artifacts/{id}/{rel}");
            let (written, shown) = self
                .tools
                .write_file(&cx.cancel, &target_url, ::axo::FileWrite::Replace(bytes))
                .await?;
            if let ::axo::Written::File(record) = written {
                records.push(record);
            }
            local_refs.push(shown);
        }

        let text = format!(
            "Pulled artifact {} (v{}, {} files) to local://artifacts/{}/:\n{}",
            id,
            detail.summary.active_version,
            local_refs.len(),
            id,
            local_refs
                .iter()
                .map(|r| format!("- {r}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let mut details = ::axo::file_details(&records);
        if let Some(obj) = details.as_object_mut() {
            obj.insert("hostId".into(), json!(host_id));
            obj.insert("id".into(), json!(id));
            obj.insert("version".into(), json!(detail.summary.active_version));
            obj.insert("paths".into(), json!(local_refs));
        }
        Ok(ToolOutput {
            content: vec![UserBlock::Text { text }],
            details: Some(details),
            ..ToolOutput::default()
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn publish(
        &self,
        cx: ToolContext,
        local_dir: PathBuf,
        source: String,
        title: String,
        existing_id: Option<String>,
        note: Option<String>,
        csp: ArtifactCsp,
        spa_fallback: bool,
        host: Option<String>,
    ) -> Result<ToolOutput, ToolError> {
        let settings = resolve_effective_settings_for_folder_path(&self.share.dirs, None)
            .settings
            .sharing;
        let target_host = self
            .share
            .resolve_target_host(host.as_deref())
            .await
            .map_err(tool_error)?;

        let next_version = if let Some(ref id) = existing_id {
            let detail = self
                .share
                .backend
                .inspect_artifact(&target_host.id, id)
                .await
                .map_err(tool_error)?;
            detail
                .versions
                .iter()
                .map(|v| v.version)
                .max()
                .unwrap_or(detail.summary.active_version)
                .saturating_add(1)
        } else {
            1
        };

        let staged = self
            .stage_and_validate(&target_host.id, local_dir, source, &csp, &settings)
            .await?;

        let project = self
            .cwd
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned);

        let meta = PublishMeta {
            target_host,
            settings,
            title,
            existing_id,
            note,
            csp,
            spa_fallback,
            project,
        };

        let can_auto_approve = meta
            .existing_id
            .as_deref()
            .is_some_and(|id| self.share.is_auto_approved(&self.session_id, id))
            && !staged.audit.has_escalation
            && meta.settings.allow_auto_approve;

        if can_auto_approve {
            let req = PublishBundleRequest {
                existing_id: meta.existing_id,
                custom_slug: None,
                title: meta.title,
                note: meta.note,
                csp: meta.csp,
                spa_fallback: meta.spa_fallback,
                expiry: None,
                password: None,
                project: meta.project,
                source_session_id: Some(self.session_id.clone()),
                files: staged.files,
            };
            return self
                .publish_and_format(&meta.target_host.id, req, true, false)
                .await
                .map_err(tool_error);
        }

        self.await_approval_and_publish(cx, meta, next_version, staged)
            .await
    }

    async fn stage_and_validate(
        &self,
        host_id: &str,
        local_dir: PathBuf,
        source: String,
        csp: &ArtifactCsp,
        settings: &ShareSettings,
    ) -> Result<StagedPublish, ToolError> {
        let limits = self
            .share
            .backend
            .host_test(host_id)
            .await
            .ok()
            .and_then(|status| status.limits)
            .map(|limits| StageLimits {
                max_artifact_bytes: limits.max_artifact_bytes,
                max_files_per_artifact: limits.max_files_per_artifact,
            })
            .unwrap_or_default();

        let theme_sync = self.share.browser_kit.current();
        let cwd = self.cwd.clone();
        let csp_for_stage = csp.clone();
        let settings_for_stage = settings.clone();
        let staged = tokio::task::spawn_blocking(move || {
            stage::stage_source(
                &source,
                &local_dir,
                &cwd,
                &csp_for_stage,
                &settings_for_stage,
                &theme_sync,
                limits,
            )
        })
        .await
        .map_err(|err| ToolError(err.to_string()))?
        .map_err(tool_error)?;

        if settings.secret_policy == SecretPolicy::HardBlock && !staged.audit.findings.is_empty() {
            let summary = staged
                .audit
                .findings
                .iter()
                .map(|f| format!("{}: {} ({})", f.path, f.detail, f.kind))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(ToolError(format!(
                "Artifact publish blocked by secretPolicy=hardBlock: {summary}"
            )));
        }

        Ok(staged)
    }

    async fn publish_and_format(
        &self,
        host_id: &str,
        req: PublishBundleRequest,
        auto_approved: bool,
        enable_auto_approve: bool,
    ) -> Result<ToolOutput, ApiError> {
        let detail = self.share.publish_bundle(host_id, req).await?;
        if enable_auto_approve {
            self.share
                .set_auto_approve(&self.session_id, &detail.summary.id, true);
        }
        let auto_approve_enabled = self
            .share
            .is_auto_approved(&self.session_id, &detail.summary.id);
        Ok(published_output(
            host_id,
            detail,
            auto_approved,
            auto_approve_enabled,
        ))
    }

    async fn await_approval_and_publish(
        &self,
        cx: ToolContext,
        meta: PublishMeta,
        next_version: u32,
        staged: StagedPublish,
    ) -> Result<ToolOutput, ToolError> {
        // Spill staged file payloads to a private RAII temp directory before awaiting
        // indefinite human approval so pending cards pin zero artifact bytes in RAM.
        let cache_dir = self.share.dirs.cache.clone();
        let files_to_spill = staged.files;
        let spilled = Arc::new(
            tokio::task::spawn_blocking(move || SpilledPublish::spill(&cache_dir, files_to_spill))
                .await
                .map_err(|err| ToolError(err.to_string()))?
                .map_err(tool_error)?,
        );

        let approval = ChatArtifactApproval {
            call_id: cx.call.id.clone(),
            host_id: meta.target_host.id.clone(),
            host_name: meta.target_host.name.clone(),
            base_domain: meta.target_host.base_domain.clone(),
            existing_id: meta.existing_id.clone(),
            next_version,
            title: meta.title.clone(),
            suggested_random_id: staged.suggested_random_id.clone(),
            default_expiry: meta.settings.default_expiry,
            csp: meta.csp.clone(),
            spa_fallback: meta.spa_fallback,
            files: staged.entries.clone(),
            total_bytes: staged.total_bytes,
            audit: staged.audit.clone(),
            allow_auto_approve: meta.settings.allow_auto_approve,
            auto_approve_default: false,
        };
        let (mut rx, mut guard) =
            self.share
                .register_approval(self.session_id.clone(), cx.call.id.clone(), approval);

        loop {
            let outcome = tokio::select! {
                _ = cx.cancel.cancelled() => {
                    return Err(ToolError("Artifact publish cancelled".into()));
                }
                res = &mut rx => {
                    res.map_err(|_| ToolError("Artifact publish approval withdrawn".into()))?
                }
            };

            match outcome {
                ApprovalOutcome::Decline(reason) => {
                    guard.disarm();
                    self.share.finish_approval(&self.session_id, &cx.call.id);
                    let auto_approve_enabled = meta
                        .existing_id
                        .as_deref()
                        .is_some_and(|id| self.share.is_auto_approved(&self.session_id, id));
                    let result = ChatArtifactPublishResult {
                        status: "declined".into(),
                        host_id: meta.target_host.id,
                        id: meta.existing_id,
                        url: None,
                        version: None,
                        title: meta.title,
                        total_bytes: staged.total_bytes,
                        delta_bytes: 0,
                        file_count: staged.entries.len() as u32,
                        auto_approved: false,
                        auto_approve_enabled,
                        password_protected: false,
                        csp: meta.csp,
                        expires_at: None,
                        decline_reason: reason.clone(),
                    };
                    let text = match reason {
                        Some(reason) if !reason.trim().is_empty() => {
                            format!("Artifact publish declined by user: {reason}")
                        }
                        _ => "Artifact publish declined by user.".into(),
                    };
                    return Ok(ToolOutput {
                        content: vec![UserBlock::Text { text }],
                        details: serde_json::to_value(result).ok(),
                        ..ToolOutput::default()
                    });
                }
                ApprovalOutcome::Approve { input, reply_tx } => {
                    let spilled_clone = Arc::clone(&spilled);
                    let files = match tokio::task::spawn_blocking(move || spilled_clone.load())
                        .await
                        .map_err(|err| ApiError::Internal(err.to_string()))
                        .and_then(|res| res)
                    {
                        Ok(files) => files,
                        Err(err) => {
                            guard.disarm();
                            self.share.finish_approval(&self.session_id, &cx.call.id);
                            let _ = reply_tx.send(Ok(()));
                            return Err(tool_error(err));
                        }
                    };
                    let req = PublishBundleRequest {
                        existing_id: meta.existing_id.clone(),
                        custom_slug: input.custom_slug,
                        title: meta.title.clone(),
                        note: meta.note.clone(),
                        csp: meta.csp.clone(),
                        spa_fallback: meta.spa_fallback,
                        expiry: Some(input.expiry),
                        password: input.password,
                        project: meta.project.clone(),
                        source_session_id: Some(self.session_id.clone()),
                        files,
                    };
                    let enable_auto_approve =
                        input.auto_approve && meta.settings.allow_auto_approve;
                    match self
                        .publish_and_format(&meta.target_host.id, req, false, enable_auto_approve)
                        .await
                    {
                        Ok(output) => {
                            guard.disarm();
                            self.share.finish_approval(&self.session_id, &cx.call.id);
                            let _ = reply_tx.send(Ok(()));
                            return Ok(output);
                        }
                        Err(err @ ApiError::ShareSlugTaken { .. }) => {
                            let next_rx = self.share.rearm_approval(&self.session_id, &cx.call.id);
                            let _ = reply_tx.send(Err(err));
                            if let Some(next_rx) = next_rx {
                                rx = next_rx;
                                continue;
                            }
                            guard.disarm();
                            return Err(ToolError("Artifact publish approval withdrawn".into()));
                        }
                        Err(err) => {
                            guard.disarm();
                            self.share.finish_approval(&self.session_id, &cx.call.id);
                            let _ = reply_tx.send(Ok(()));
                            return Err(tool_error(err));
                        }
                    }
                }
            }
        }
    }
}

fn published_output(
    host_id: &str,
    detail: ArtifactDetail,
    auto_approved: bool,
    auto_approve_enabled: bool,
) -> ToolOutput {
    let s = &detail.summary;
    let delta_bytes = detail
        .versions
        .iter()
        .find(|v| v.version == s.active_version)
        .or_else(|| detail.versions.last())
        .map(|v| v.delta_bytes)
        .unwrap_or(s.total_bytes);
    let result = ChatArtifactPublishResult {
        status: "published".into(),
        host_id: host_id.to_owned(),
        id: Some(s.id.clone()),
        url: Some(s.url.clone()),
        version: Some(s.active_version),
        title: s.title.clone(),
        total_bytes: s.total_bytes,
        delta_bytes,
        file_count: s.file_count,
        auto_approved,
        auto_approve_enabled,
        password_protected: s.password_protected,
        csp: s.csp.clone(),
        expires_at: s.expires_at.clone(),
        decline_reason: None,
    };
    let mode = if auto_approved {
        " (auto-approved)"
    } else {
        ""
    };
    let text = format!(
        "Published artifact {} (v{}){} at {}",
        s.id, s.active_version, mode, s.url
    );
    ToolOutput {
        content: vec![UserBlock::Text { text }],
        details: serde_json::to_value(result).ok(),
        ..ToolOutput::default()
    }
}

/// Blocks `artifact` `publish` calls from subagent sessions (`scope.depth > 0`).
pub(crate) struct ArtifactPolicy;

#[async_trait]
impl axo::ToolPolicy for ArtifactPolicy {
    async fn before_tool_call(
        &self,
        scope: &axo::ToolScope,
        call: BeforeToolCallContext<'_>,
        _cancel: &CancellationToken,
    ) -> Result<ToolCallDecision, ToolError> {
        let call = call.tool_call;
        if call.name == "artifact"
            && scope.depth > 0
            && call.arguments.get("action").and_then(Value::as_str) == Some("publish")
        {
            return Ok(ToolCallDecision::Block {
                reason: Some(
                    "Only the root chat can publish artifacts. Draft files in local:// and let the root session publish.".into(),
                ),
                terminate: false,
                origin: None,
            });
        }
        Ok(ToolCallDecision::Allow)
    }

    fn origin(&self) -> Option<&str> {
        Some("axome")
    }
}

fn remove_stale_files(dest: &Path, keep_rel: &HashSet<PathBuf>) -> Result<(), ApiError> {
    if !dest.exists() {
        return Ok(());
    }
    remove_stale_files_in(dest, dest, keep_rel)
}

fn remove_stale_files_in(
    root: &Path,
    current: &Path,
    keep_rel: &HashSet<PathBuf>,
) -> Result<(), ApiError> {
    let entries = std::fs::read_dir(current)
        .map_err(|err| ApiError::Io(format!("{}: {err}", current.display())))?;
    for entry in entries {
        let entry = entry.map_err(|err| ApiError::Io(err.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|err| ApiError::Io(format!("{}: {err}", path.display())))?;
        if file_type.is_dir() {
            remove_stale_files_in(root, &path, keep_rel)?;
            // Prune directory only if empty after stale file removal.
            let is_empty = std::fs::read_dir(&path)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false);
            if is_empty {
                let _ = std::fs::remove_dir(&path);
            }
        } else {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            if !keep_rel.contains(rel) {
                std::fs::remove_file(&path)
                    .map_err(|err| ApiError::Io(format!("{}: {err}", path.display())))?;
            }
        }
    }
    Ok(())
}

impl ShareService {
    pub(crate) fn host_tools(self: &Arc<Self>) -> Vec<HostTool> {
        let share = Arc::clone(self);
        vec![HostTool::deferred(Arc::new(move |session_tools| {
            let cx = session_tools.schemes.context();
            Arc::new(ArtifactTool {
                share: Arc::clone(&share),
                tools: Arc::clone(&session_tools),
                session_id: cx.session_id.clone(),
                cwd: cx.cwd.clone(),
                fallback_local_dir: cx.session_dir.join("local"),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["pull", "publish"],
                            "description": "Pull a published artifact into local://artifacts/<id>/ or publish a file/directory."
                        },
                        "id": {
                            "type": "string",
                            "description": "Artifact id (required for pull; optional for publish to push a new version of an existing artifact)."
                        },
                        "host": {
                            "type": "string",
                            "description": "Optional target share host id."
                        },
                        "source": {
                            "type": "string",
                            "description": "File or directory path to publish (local://... or path inside workspace)."
                        },
                        "title": {
                            "type": "string",
                            "description": "Display title for the published artifact."
                        },
                        "note": {
                            "type": "string",
                            "description": "Optional version note."
                        },
                        "csp": {
                            "type": "object",
                            "description": "Content-Security-Policy mode (default selfContained).",
                            "oneOf": [
                                {
                                    "type": "object",
                                    "properties": { "kind": { "const": "selfContained" } },
                                    "required": ["kind"],
                                    "additionalProperties": false
                                },
                                {
                                    "type": "object",
                                    "properties": {
                                        "kind": { "const": "external" },
                                        "connectSrc": { "type": "array", "items": { "type": "string" } },
                                        "imgSrc": { "type": "array", "items": { "type": "string" } },
                                        "scriptSrc": { "type": "array", "items": { "type": "string" } }
                                    },
                                    "required": ["kind"],
                                    "additionalProperties": false
                                }
                            ]
                        },
                        "spaFallback": {
                            "type": "boolean",
                            "default": false
                        }
                    },
                    "required": ["action"],
                    "additionalProperties": false
                }),
            })
        }))]
    }
}
