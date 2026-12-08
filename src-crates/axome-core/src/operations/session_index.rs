use crate::{
    errors::ApiError,
    services::{folders::resolve_folder, session_index::Mark},
    Host,
};
use axome_protocol::session::SessionIndexSnapshot;

impl Host {
    pub fn session_index_get(&self, folder_path: String) -> Result<SessionIndexSnapshot, ApiError> {
        self.session_index.bind_runtime();
        let folder = resolve_folder(&folder_path)?;
        self.session_index.folder_snapshot(&folder)
    }

    pub fn session_index_refresh(
        &self,
        folder_path: String,
    ) -> Result<SessionIndexSnapshot, ApiError> {
        self.session_index.bind_runtime();
        let folder = resolve_folder(&folder_path)?;
        self.session_index.refresh_folder(&folder)
    }

    pub fn session_index_set_archived(
        &self,
        folder_path: String,
        session_id: String,
        archived: bool,
    ) -> Result<SessionIndexSnapshot, ApiError> {
        self.session_index.bind_runtime();
        let folder = resolve_folder(&folder_path)?;
        self.session_index
            .set_mark(&folder, &session_id, Mark::Archived, archived)
    }

    pub fn session_index_set_pinned(
        &self,
        folder_path: String,
        session_id: String,
        pinned: bool,
    ) -> Result<SessionIndexSnapshot, ApiError> {
        self.session_index.bind_runtime();
        let folder = resolve_folder(&folder_path)?;
        self.session_index
            .set_mark(&folder, &session_id, Mark::Pinned, pinned)
    }
}
