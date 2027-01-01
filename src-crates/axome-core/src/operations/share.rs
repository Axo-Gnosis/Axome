use std::path::Path;

use axome_protocol::share::{
    ArtifactApproveInput, ArtifactDetail, ArtifactExpiry, ArtifactSummary, ShareHost,
    ShareHostStatus,
};

use crate::{
    errors::ApiError,
    services::{folders::resolve_folder, share::UpdateArtifactRequest},
    Host,
};

impl Host {
    pub fn chat_artifact_approve(
        &self,
        folder_path: String,
        session_id: String,
        call_id: String,
        input: ArtifactApproveInput,
    ) -> Result<(), ApiError> {
        let folder = resolve_folder(&folder_path)?;
        self.axo.block_on(
            self.axo
                .artifact_approve(&folder, &session_id, &call_id, input),
        )??;
        Ok(())
    }

    pub fn chat_artifact_decline(
        &self,
        folder_path: String,
        session_id: String,
        call_id: String,
        reason: Option<String>,
    ) -> Result<(), ApiError> {
        let folder = resolve_folder(&folder_path)?;
        self.axo
            .artifact_decline(&folder, &session_id, &call_id, reason)
    }

    pub fn chat_artifact_set_auto_approve(
        &self,
        folder_path: String,
        session_id: String,
        artifact_id: String,
        enabled: bool,
    ) -> Result<(), ApiError> {
        let folder = resolve_folder(&folder_path)?;
        self.axo
            .artifact_set_auto_approve(&folder, &session_id, &artifact_id, enabled)
    }

    pub fn share_hosts_list(&self) -> Result<Vec<ShareHost>, ApiError> {
        self.axo.block_on(self.share.backend.hosts())?
    }

    pub fn share_hosts_status(&self) -> Result<Vec<ShareHostStatus>, ApiError> {
        self.axo.block_on(self.share.backend.hosts_status())?
    }

    pub fn share_host_test(&self, id: String) -> Result<ShareHostStatus, ApiError> {
        self.axo.block_on(self.share.backend.host_test(&id))?
    }

    pub fn share_artifacts_list(
        &self,
        host_id: Option<String>,
    ) -> Result<Vec<ArtifactSummary>, ApiError> {
        self.axo
            .block_on(self.share.backend.list_artifacts(host_id.as_deref()))?
    }

    pub fn share_artifact_inspect(
        &self,
        host_id: String,
        id: String,
    ) -> Result<ArtifactDetail, ApiError> {
        self.axo
            .block_on(self.share.backend.inspect_artifact(&host_id, &id))?
    }

    pub fn share_artifact_download(
        &self,
        host_id: String,
        id: String,
        destination: String,
    ) -> Result<String, ApiError> {
        let dest = Path::new(&destination);
        self.axo
            .block_on(self.share.download_bundle_to(&host_id, &id, dest))??;
        Ok(destination)
    }

    pub fn share_artifact_update(
        &self,
        host_id: String,
        id: String,
        title: Option<String>,
        new_slug: Option<String>,
        expiry: Option<ArtifactExpiry>,
        lock_csp_self_contained: bool,
    ) -> Result<ArtifactDetail, ApiError> {
        let req = UpdateArtifactRequest {
            title,
            new_slug,
            expiry,
            lock_csp_self_contained,
        };
        self.axo
            .block_on(self.share.update_metadata(&host_id, &id, req))?
    }

    pub fn share_artifact_set_password(
        &self,
        host_id: String,
        id: String,
        password: Option<String>,
    ) -> Result<ArtifactDetail, ApiError> {
        self.axo
            .block_on(self.share.set_password(&host_id, &id, password))?
    }

    pub fn share_artifact_rollback(
        &self,
        host_id: String,
        id: String,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        self.axo
            .block_on(self.share.set_active_version(&host_id, &id, version))?
    }

    pub fn share_artifact_drop_version(
        &self,
        host_id: String,
        id: String,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        self.axo
            .block_on(self.share.drop_version(&host_id, &id, version))?
    }

    pub fn share_artifact_revoke(&self, host_id: String, id: String) -> Result<(), ApiError> {
        self.axo.block_on(self.share.revoke(&host_id, &id))?
    }

    pub fn share_artifact_revoke_all(&self, host_id: String) -> Result<u32, ApiError> {
        self.axo.block_on(self.share.revoke_all(&host_id))?
    }
}
