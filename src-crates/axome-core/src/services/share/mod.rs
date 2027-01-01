//! Host-side web artifact staging, approvals, and `axome-share` backend coordination.

pub(crate) mod approvals;
mod audit;
pub mod backend;
pub(crate) mod scheme;
pub(crate) mod stage;
pub(crate) mod tool;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axome_protocol::share::{
    validate_artifact_rel_path, ArtifactApproveInput, ArtifactDetail, ChatArtifactApproval,
    ShareHost,
};
use tokio::sync::oneshot;

use approvals::{
    ApprovalChangeCallback, ApprovalOutcome, AutoApproveStore, PendingArtifactApprovals,
    WithdrawGuard,
};
pub use backend::{
    ArtifactBundleFile, NoopShareBackend, PublishBundleRequest, ShareBackend, StagedFile,
    UpdateArtifactRequest,
};

use crate::errors::ApiError;
use crate::events::{deliver, EventSink, HostEvent};
use crate::services::browser_kit::BrowserThemeStore;
use crate::HostDirs;

pub struct ShareService {
    pub(crate) backend: Arc<dyn ShareBackend>,
    pub(crate) dirs: HostDirs,
    pub(crate) browser_kit: Arc<BrowserThemeStore>,
    events: EventSink<HostEvent>,
    approvals: Arc<PendingArtifactApprovals>,
    auto_approve: AutoApproveStore,
}

impl ShareService {
    pub(crate) fn new(
        backend: Arc<dyn ShareBackend>,
        dirs: HostDirs,
        browser_kit: Arc<BrowserThemeStore>,
        events: EventSink<HostEvent>,
    ) -> Self {
        Self {
            backend,
            dirs,
            browser_kit,
            events,
            approvals: Arc::new(PendingArtifactApprovals::new()),
            auto_approve: AutoApproveStore::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn noop(dirs: HostDirs, events: EventSink<HostEvent>) -> Arc<Self> {
        Arc::new(Self::new(
            Arc::new(NoopShareBackend),
            dirs,
            Arc::new(BrowserThemeStore::new()),
            events,
        ))
    }

    pub(crate) fn has_hosts(&self) -> bool {
        self.backend.has_hosts()
    }

    pub(crate) fn bind_session_notifier(&self, callback: ApprovalChangeCallback) {
        self.approvals.bind_notifier(callback);
    }

    pub(crate) fn register_approval(
        &self,
        session_id: String,
        call_id: String,
        approval: ChatArtifactApproval,
    ) -> (oneshot::Receiver<ApprovalOutcome>, WithdrawGuard) {
        self.approvals.register(session_id, call_id, approval)
    }

    pub(crate) fn rearm_approval(
        &self,
        session_id: &str,
        call_id: &str,
    ) -> Option<oneshot::Receiver<ApprovalOutcome>> {
        self.approvals.rearm(session_id, call_id)
    }

    pub(crate) fn finish_approval(&self, session_id: &str, call_id: &str) {
        self.approvals.finish(session_id, call_id);
    }

    pub(crate) fn pending_for_session(&self, session_id: &str) -> Vec<ChatArtifactApproval> {
        self.approvals.pending_for_session(session_id)
    }

    pub(crate) async fn approve(
        &self,
        session_id: &str,
        call_id: &str,
        input: ArtifactApproveInput,
    ) -> Result<(), ApiError> {
        self.approvals.approve(session_id, call_id, input).await
    }

    pub(crate) fn decline(
        &self,
        session_id: &str,
        call_id: &str,
        reason: Option<String>,
    ) -> Result<(), ApiError> {
        self.approvals.decline(session_id, call_id, reason)
    }

    pub(crate) fn is_auto_approved(&self, session_id: &str, artifact_id: &str) -> bool {
        self.auto_approve.is_enabled(session_id, artifact_id)
    }

    pub(crate) fn set_auto_approve(&self, session_id: &str, artifact_id: &str, enabled: bool) {
        self.auto_approve.set(session_id, artifact_id, enabled);
    }

    pub(crate) fn clear_session(&self, session_id: &str) {
        self.auto_approve.clear_session(session_id);
    }

    pub(crate) async fn resolve_target_host(
        &self,
        explicit_host: Option<&str>,
    ) -> Result<ShareHost, ApiError> {
        let hosts = self.backend.hosts().await?;
        if let Some(id) = explicit_host {
            return hosts
                .into_iter()
                .find(|h| h.id == id)
                .ok_or_else(|| ApiError::NotFound(format!("Share host '{id}'")));
        }
        hosts
            .iter()
            .find(|h| h.is_default)
            .cloned()
            .or_else(|| hosts.into_iter().next())
            .ok_or_else(|| ApiError::Service("No share host configured".into()))
    }

    pub(crate) async fn find_artifact(
        &self,
        host_id: Option<&str>,
        id: &str,
    ) -> Result<(String, ArtifactDetail), ApiError> {
        if let Some(host_id) = host_id {
            let detail = self.backend.inspect_artifact(host_id, id).await?;
            return Ok((host_id.to_owned(), detail));
        }
        let hosts = self.backend.hosts().await?;
        if hosts.is_empty() {
            return Err(ApiError::Service("No share host configured".into()));
        }
        // Check default host first for deterministic resolution when an id exists on multiple hosts.
        let mut ordered = Vec::with_capacity(hosts.len());
        for host in &hosts {
            if host.is_default {
                ordered.push(&host.id);
            }
        }
        for host in &hosts {
            if !host.is_default {
                ordered.push(&host.id);
            }
        }
        let mut last_err = None;
        for candidate in ordered {
            match self.backend.inspect_artifact(candidate, id).await {
                Ok(detail) => return Ok((candidate.clone(), detail)),
                Err(ApiError::NotFound(_)) => continue,
                Err(err) => last_err = Some(err),
            }
        }
        Err(last_err.unwrap_or_else(|| ApiError::NotFound(format!("Artifact '{id}'"))))
    }

    pub(crate) async fn download_bundle_to(
        &self,
        host_id: &str,
        id: &str,
        destination: &Path,
    ) -> Result<Vec<PathBuf>, ApiError> {
        let files = self.backend.pull_bundle(host_id, id).await?;
        let mut validated = Vec::with_capacity(files.len());
        for file in files {
            let rel = validate_artifact_rel_path(&file.path).map_err(ApiError::InvalidArgument)?;
            validated.push((PathBuf::from(rel), file.bytes));
        }
        tokio::fs::create_dir_all(destination)
            .await
            .map_err(|err| ApiError::Io(format!("{}: {err}", destination.display())))?;
        let mut written = Vec::with_capacity(validated.len());
        for (rel, bytes) in validated {
            let target = destination.join(&rel);
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|err| ApiError::Io(format!("{}: {err}", parent.display())))?;
            }
            tokio::fs::write(&target, &bytes)
                .await
                .map_err(|err| ApiError::Io(format!("{}: {err}", target.display())))?;
            written.push(target);
        }
        Ok(written)
    }

    pub(crate) async fn publish_bundle(
        &self,
        host_id: &str,
        req: PublishBundleRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        let detail = self.backend.publish_bundle(host_id, req).await?;
        deliver(&self.events, HostEvent::SharesChanged);
        Ok(detail)
    }

    pub(crate) async fn update_metadata(
        &self,
        host_id: &str,
        id: &str,
        req: UpdateArtifactRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        if let Some(slug) = req.new_slug.as_deref() {
            axome_protocol::share::valid_artifact_slug(slug).map_err(ApiError::InvalidArgument)?;
        }
        let detail = self.backend.update_metadata(host_id, id, req).await?;
        deliver(&self.events, HostEvent::SharesChanged);
        Ok(detail)
    }

    pub(crate) async fn set_password(
        &self,
        host_id: &str,
        id: &str,
        password: Option<String>,
    ) -> Result<ArtifactDetail, ApiError> {
        let detail = self.backend.set_password(host_id, id, password).await?;
        deliver(&self.events, HostEvent::SharesChanged);
        Ok(detail)
    }

    pub(crate) async fn set_active_version(
        &self,
        host_id: &str,
        id: &str,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        let detail = self
            .backend
            .set_active_version(host_id, id, version)
            .await?;
        deliver(&self.events, HostEvent::SharesChanged);
        Ok(detail)
    }

    pub(crate) async fn drop_version(
        &self,
        host_id: &str,
        id: &str,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        let detail = self.backend.drop_version(host_id, id, version).await?;
        deliver(&self.events, HostEvent::SharesChanged);
        Ok(detail)
    }

    pub(crate) async fn revoke(&self, host_id: &str, id: &str) -> Result<(), ApiError> {
        self.backend.revoke(host_id, id).await?;
        deliver(&self.events, HostEvent::SharesChanged);
        Ok(())
    }

    pub(crate) async fn revoke_all(&self, host_id: &str) -> Result<u32, ApiError> {
        let count = self.backend.revoke_all(host_id).await?;
        deliver(&self.events, HostEvent::SharesChanged);
        Ok(count)
    }
}

#[cfg(test)]
mod tests;
