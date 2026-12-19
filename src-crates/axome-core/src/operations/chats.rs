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

fn copy_folder(path: &str) -> Result<PathBuf, ApiError> {
    if !Path::new(path).is_absolute() {
        return Err(ApiError::InvalidArgument(
            "Chat folders must be absolute".into(),
        ));
    }
    resolve_folder(path)
}

impl Host {
    pub fn chats_sweep(&self) {
        self.session_index.bind_runtime();
        self.session_index.sweep();
    }

    pub fn chats_list(&self) -> Result<ChatList, ApiError> {
        self.session_index.list()
    }

    pub fn chat_set_pinned(
        &self,
        _folder_path: String,
        session_id: String,
        pinned: bool,
    ) -> Result<(), ApiError> {
        self.session_index
            .set_mark(&session_id, Mark::Pinned, pinned)
    }

    pub fn chat_seen(&self, _folder_path: String, session_id: String) -> Result<(), ApiError> {
        self.session_index.set_unseen(&session_id, false)?;
        Ok(())
    }

    pub fn chat_done(&self, _folder_path: String, session_id: String) -> Result<(), ApiError> {
        if !self.session_index.contains(&session_id)? {
            return Err(ApiError::NotFound(format!("chat {session_id}")));
        }
        self.axo.block_on(self.axo.finish(&session_id))??;
        self.session_index.set_mark(&session_id, Mark::Done, true)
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
        let folder = copy_folder(&folder_path)?;
        let transfer = self.dirs.cache.join("transfer");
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
        let folder = copy_folder(&target_folder)?;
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
