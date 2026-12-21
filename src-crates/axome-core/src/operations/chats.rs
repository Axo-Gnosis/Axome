use std::{
    fs::DirBuilder,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use axome_protocol::session::{ChatCopied, ChatList};
use tempfile::TempPath;

use crate::{
    errors::ApiError,
    services::{
        axo::{axo_error, config},
        folders::{home_dir, resolve_folder},
        session_index::Mark,
    },
    Host,
};

fn require_absolute(path: &str) -> Result<(), ApiError> {
    if Path::new(path).is_absolute() {
        return Ok(());
    }
    Err(ApiError::InvalidArgument(
        "Chat folders must be absolute".into(),
    ))
}

/// The folder a chat was recorded in. Its journal lives in axo's store, so a
/// folder that no longer exists still names the chat: use the recorded path.
/// Any other failure (unreadable, not a directory) still refuses.
pub(crate) fn recorded_folder(path: &str) -> Result<PathBuf, ApiError> {
    require_absolute(path)?;
    match resolve_folder(path) {
        Err(ApiError::FolderMissing { .. }) => Ok(PathBuf::from(path)),
        resolved => resolved,
    }
}

/// The folder a chat is copied into must exist.
fn destination_folder(path: &str) -> Result<PathBuf, ApiError> {
    require_absolute(path)?;
    resolve_folder(path)
}

impl Host {
    pub fn chats_sweep(&self) {
        self.session_index.sweep();
    }

    pub fn chats_list(&self) -> Result<ChatList, ApiError> {
        self.session_index.list()
    }

    pub fn chats_folder_ready(&self, folder_path: String) -> Result<bool, ApiError> {
        let folder = resolve_folder(&folder_path)?;
        Ok(self.session_index.folder_ready(&folder))
    }

    pub fn chat_set_pinned(&self, session_id: String, pinned: bool) -> Result<(), ApiError> {
        self.session_index
            .set_mark(&session_id, Mark::Pinned, pinned)
    }

    pub fn chat_seen(&self, session_id: String, run_id: String) -> Result<(), ApiError> {
        self.session_index.mark_seen(&session_id, &run_id)?;
        Ok(())
    }

    /// Stops everything the chat is running and waits for it; returns whether it is pinned.
    pub fn chat_release(&self, session_id: String) -> Result<bool, ApiError> {
        self.axo.block_on(self.axo.release(&session_id))??;
        Ok(self.session_index.is_pinned(&session_id))
    }

    pub fn chat_done(&self, session_id: String) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.finish(&session_id))?
    }

    pub fn chats_home(&self) -> Result<String, ApiError> {
        let configured = config::home_folder(&self.dirs).map_err(axo_error)?;
        let path = configured.as_deref().unwrap_or("~/Axome");
        let folder = match path.strip_prefix("~/") {
            Some(rest) => home_dir()
                .ok_or_else(|| ApiError::NotFound("$HOME".into()))?
                .join(rest.trim_start_matches('/')),
            None => PathBuf::from(path),
        };
        if !folder.is_absolute() {
            return Err(ApiError::InvalidArgument(
                "axo.homeFolder must be absolute or start with ~/".into(),
            ));
        }
        std::fs::create_dir_all(&folder)?;
        Ok(folder.canonicalize()?.to_string_lossy().into_owned())
    }

    pub fn chat_export(
        &self,
        folder_path: String,
        session_id: String,
    ) -> Result<TempPath, ApiError> {
        let folder = recorded_folder(&folder_path)?;
        let transfer = self.dirs.transfer();
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&transfer)?;
        // pack_session creates the archive exclusively. Arm cleanup before it starts.
        let archive = TempPath::try_from_path(transfer.join(uuid::Uuid::new_v4().to_string()))?;
        self.axo
            .block_on(self.axo.pack(&folder, &session_id, &archive))??;
        Ok(archive)
    }

    pub fn chat_import(
        &self,
        archive: &Path,
        target_folder: String,
    ) -> Result<ChatCopied, ApiError> {
        let folder = destination_folder(&target_folder)?;
        self.axo.block_on(self.axo.unpack(archive, &folder))?
    }

    pub fn chat_copy(
        &self,
        folder_path: String,
        session_id: String,
        target_folder: String,
    ) -> Result<ChatCopied, ApiError> {
        let archive = self.chat_export(folder_path, session_id)?;
        self.chat_import(&archive, target_folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn only_a_missing_source_falls_back_to_the_recorded_path() {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| root.path().join(name).to_string_lossy().into_owned();

        let gone = path("gone");
        assert_eq!(recorded_folder(&gone).unwrap(), PathBuf::from(&gone));
        assert!(matches!(
            destination_folder(&gone),
            Err(ApiError::FolderMissing { .. })
        ));
        assert!(matches!(
            recorded_folder("relative/gone"),
            Err(ApiError::InvalidArgument(_))
        ));

        fs::write(root.path().join("file"), "").unwrap();
        assert!(matches!(
            recorded_folder(&path("file")),
            Err(ApiError::InvalidArgument(_))
        ));
        assert!(matches!(
            recorded_folder(&path("file/below")),
            Err(ApiError::InvalidArgument(_))
        ));

        // An unreadable folder exists: it must not be mistaken for a deleted one.
        let locked = root.path().join("locked");
        fs::create_dir_all(locked.join("chat")).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let result = recorded_folder(&path("locked/chat"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        // Root ignores permissions; the check only means something for other users.
        if unsafe { libc::geteuid() } != 0 {
            assert!(matches!(result, Err(ApiError::Io(_))), "{result:?}");
        }
    }
}
