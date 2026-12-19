pub use axome_protocol::local::HostDirs;
pub(crate) use axome_protocol::local::SETTINGS_FILE;
#[cfg(unix)]
use std::fs::DirBuilder;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub(crate) const FOLDER_CONFIG_DIR: &str = ".axome";
/// axo's definitions (prompts, agents, modes, keywords, skills, extensions) inside a config dir,
/// apart from Axome's own files.
pub(crate) const AXO_DIR: &str = "axo";

pub fn folder_settings_path(folder: &Path) -> PathBuf {
    folder.join(FOLDER_CONFIG_DIR).join(SETTINGS_FILE)
}

/// Create `dir` (and any missing ancestors) with mode 0o700 set
/// atomically at creation, so the leaf directory is never world-
/// traversable even briefly. Falls back to a chmod after creation when
/// the dir already exists or on non-unix targets.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        if dir.is_dir() {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            return Ok(());
        }
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(dir)?;
        // Recursive creation only applies the mode to the leaf dir on
        // some platforms; tighten the leaf explicitly so callers always
        // see 0o700 regardless of which ancestor segments were new.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}
