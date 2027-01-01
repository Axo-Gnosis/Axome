//! Transport-agnostic backend trait for `axome-share` hosts.
//!
//! `axome-core` stays free of `iroh` and QUIC dependencies; `axome-server`
//! injects a concrete implementation via `HostOptions::share_backend`.

use async_trait::async_trait;
use axome_protocol::share::{
    ArtifactCsp, ArtifactDetail, ArtifactExpiry, ArtifactFileEntry, ArtifactSummary, ShareHost,
    ShareHostStatus,
};

use crate::errors::ApiError;

/// In-memory artifact file returned by `ShareBackend`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactBundleFile {
    pub path: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct StagedFile {
    pub entry: ArtifactFileEntry,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct PublishBundleRequest {
    pub existing_id: Option<String>,
    pub custom_slug: Option<String>,
    pub title: String,
    pub note: Option<String>,
    pub csp: ArtifactCsp,
    pub spa_fallback: bool,
    pub expiry: Option<ArtifactExpiry>,
    pub password: Option<String>,
    pub project: Option<String>,
    pub source_session_id: Option<String>,
    pub files: Vec<StagedFile>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateArtifactRequest {
    pub title: Option<String>,
    pub new_slug: Option<String>,
    pub expiry: Option<ArtifactExpiry>,
    pub lock_csp_self_contained: bool,
}

#[async_trait]
pub trait ShareBackend: Send + Sync {
    /// Fast synchronous check used when building session options to decide whether
    /// to register the `artifact://` scheme and `artifact` tool.
    fn has_hosts(&self) -> bool;

    async fn hosts(&self) -> Result<Vec<ShareHost>, ApiError>;

    async fn hosts_status(&self) -> Result<Vec<ShareHostStatus>, ApiError>;

    async fn host_test(&self, host_id: &str) -> Result<ShareHostStatus, ApiError>;

    async fn list_artifacts(&self, host_id: Option<&str>)
        -> Result<Vec<ArtifactSummary>, ApiError>;

    async fn inspect_artifact(&self, host_id: &str, id: &str) -> Result<ArtifactDetail, ApiError>;

    async fn read_artifact_file(
        &self,
        host_id: &str,
        id: &str,
        path: &str,
    ) -> Result<ArtifactBundleFile, ApiError>;

    async fn pull_bundle(
        &self,
        host_id: &str,
        id: &str,
    ) -> Result<Vec<ArtifactBundleFile>, ApiError>;

    async fn publish_bundle(
        &self,
        host_id: &str,
        req: PublishBundleRequest,
    ) -> Result<ArtifactDetail, ApiError>;

    async fn update_metadata(
        &self,
        host_id: &str,
        id: &str,
        req: UpdateArtifactRequest,
    ) -> Result<ArtifactDetail, ApiError>;

    async fn set_password(
        &self,
        host_id: &str,
        id: &str,
        password: Option<String>,
    ) -> Result<ArtifactDetail, ApiError>;

    async fn set_active_version(
        &self,
        host_id: &str,
        id: &str,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError>;

    async fn drop_version(
        &self,
        host_id: &str,
        id: &str,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError>;

    async fn revoke(&self, host_id: &str, id: &str) -> Result<(), ApiError>;

    async fn revoke_all(&self, host_id: &str) -> Result<u32, ApiError>;
}

/// Default backend used when no share hosts are configured (or in unit tests).
pub struct NoopShareBackend;

fn no_host() -> ApiError {
    ApiError::Service("No share host configured".into())
}

#[async_trait]
impl ShareBackend for NoopShareBackend {
    fn has_hosts(&self) -> bool {
        false
    }

    async fn hosts(&self) -> Result<Vec<ShareHost>, ApiError> {
        Ok(Vec::new())
    }

    async fn hosts_status(&self) -> Result<Vec<ShareHostStatus>, ApiError> {
        Ok(Vec::new())
    }

    async fn host_test(&self, _host_id: &str) -> Result<ShareHostStatus, ApiError> {
        Err(no_host())
    }

    async fn list_artifacts(
        &self,
        _host_id: Option<&str>,
    ) -> Result<Vec<ArtifactSummary>, ApiError> {
        Ok(Vec::new())
    }

    async fn inspect_artifact(
        &self,
        _host_id: &str,
        _id: &str,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(no_host())
    }

    async fn read_artifact_file(
        &self,
        _host_id: &str,
        _id: &str,
        _path: &str,
    ) -> Result<ArtifactBundleFile, ApiError> {
        Err(no_host())
    }

    async fn pull_bundle(
        &self,
        _host_id: &str,
        _id: &str,
    ) -> Result<Vec<ArtifactBundleFile>, ApiError> {
        Err(no_host())
    }

    async fn publish_bundle(
        &self,
        _host_id: &str,
        _req: PublishBundleRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(no_host())
    }

    async fn update_metadata(
        &self,
        _host_id: &str,
        _id: &str,
        _req: UpdateArtifactRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(no_host())
    }

    async fn set_password(
        &self,
        _host_id: &str,
        _id: &str,
        _password: Option<String>,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(no_host())
    }

    async fn set_active_version(
        &self,
        _host_id: &str,
        _id: &str,
        _version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(no_host())
    }

    async fn drop_version(
        &self,
        _host_id: &str,
        _id: &str,
        _version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        Err(no_host())
    }

    async fn revoke(&self, _host_id: &str, _id: &str) -> Result<(), ApiError> {
        Err(no_host())
    }

    async fn revoke_all(&self, _host_id: &str) -> Result<u32, ApiError> {
        Err(no_host())
    }
}
