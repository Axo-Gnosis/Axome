use axome_protocol::notes::{Note, NoteDeleted, NoteInput, NoteSaved};

use crate::{errors::ApiError, services::folders::resolve_folder, Host};

impl Host {
    pub fn notes_list(&self, folder_path: String) -> Result<Vec<Note>, ApiError> {
        self.notes.list(&resolve_folder(&folder_path)?)
    }

    pub fn notes_save(&self, folder_path: String, input: NoteInput) -> Result<NoteSaved, ApiError> {
        self.notes.save(&resolve_folder(&folder_path)?, input)
    }

    pub fn notes_archive(
        &self,
        folder_path: String,
        note_id: String,
        archived: bool,
    ) -> Result<(), ApiError> {
        self.notes
            .archive(&resolve_folder(&folder_path)?, &note_id, archived)
    }

    pub fn notes_delete(
        &self,
        folder_path: String,
        note_id: String,
    ) -> Result<NoteDeleted, ApiError> {
        self.notes.delete(&resolve_folder(&folder_path)?, &note_id)
    }

    /// The checked project-relative path of an existing note's attachment file.
    /// The file can still change between this check and the viewer's read.
    pub fn notes_resolve_attachment(
        &self,
        folder_path: String,
        note_id: String,
        name: String,
    ) -> Result<String, ApiError> {
        let folder = resolve_folder(&folder_path)?;
        let path = self.notes.attachment(&folder, &note_id, &name)?;
        let relative = path
            .strip_prefix(&folder)
            .map_err(|_| ApiError::Internal("Note attachment outside its folder".into()))?;
        Ok(relative.to_string_lossy().into_owned())
    }

    pub fn notes_rename_tag(
        &self,
        folder_path: String,
        from: String,
        to: Option<String>,
    ) -> Result<(), ApiError> {
        self.notes
            .rename_tag(&resolve_folder(&folder_path)?, &from, to.as_deref())
    }
}
