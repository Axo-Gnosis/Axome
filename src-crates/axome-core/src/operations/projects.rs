use std::path::{Path, PathBuf};

use axome_protocol::folder::ProjectRow;

use crate::{
    errors::ApiError,
    events::{deliver, HostEvent},
    services::{folders::resolve_folder, projects},
    Host,
};

fn require_project_folder(path: &str) -> Result<PathBuf, ApiError> {
    if !Path::new(path).is_absolute() {
        return Err(ApiError::InvalidArgument(
            "Project folders must be absolute".into(),
        ));
    }
    resolve_folder(path)
}

impl Host {
    pub fn projects_list(&self) -> Result<Vec<ProjectRow>, ApiError> {
        let mut rows = projects::list(self.db.read().conn())?;
        for row in &mut rows {
            row.exists = Path::new(&row.folder_path).is_dir();
        }
        Ok(rows)
    }

    pub fn project_opened(&self, folder_path: String) -> Result<(), ApiError> {
        let folder = require_project_folder(&folder_path)?;
        projects::opened(self.db.write().conn(), &folder.to_string_lossy())?;
        deliver(&self.events, HostEvent::ProjectsChanged);
        Ok(())
    }

    pub fn project_set_pinned(&self, folder_path: String, pinned: bool) -> Result<(), ApiError> {
        let folder = if pinned {
            require_project_folder(&folder_path)?
        } else {
            crate::operations::chats::recorded_folder(&folder_path)?
        };
        let changed =
            projects::set_pinned(self.db.write().conn(), &folder.to_string_lossy(), pinned)?;
        if changed {
            deliver(&self.events, HostEvent::ProjectsChanged);
        }
        Ok(())
    }

    pub fn project_dismiss(&self, folder_path: String) -> Result<(), ApiError> {
        let folder = crate::operations::chats::recorded_folder(&folder_path)?;
        projects::dismiss(self.db.write().conn(), &folder.to_string_lossy())?;
        deliver(&self.events, HostEvent::ProjectsChanged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink, sync::Arc};

    use super::*;
    use crate::{HostDirs, HostOptions};

    fn test_host(root: &Path) -> Host {
        Host::new(
            HostOptions::new(HostDirs::under(root), "test.db"),
            Arc::new(|_| Ok(())),
        )
        .unwrap()
    }

    #[test]
    fn canonicalizes_symlinks_and_trailing_slashes() {
        let temp = tempfile::tempdir().unwrap();
        let host = test_host(temp.path());
        let target = temp.path().join("project");
        fs::create_dir(&target).unwrap();
        let canonical = fs::canonicalize(&target)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let link = temp.path().join("project-link");
        symlink(&target, &link).unwrap();
        let via_link = format!("{}/", link.to_string_lossy());

        host.project_opened(via_link.clone()).unwrap();
        let rows = host.projects_list().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].folder_path, canonical);
        assert!(!rows[0].pinned);

        host.project_set_pinned(via_link.clone(), true).unwrap();
        let rows = host.projects_list().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].folder_path, canonical);
        assert!(rows[0].pinned);

        host.project_set_pinned(via_link, false).unwrap();
        let rows = host.projects_list().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].folder_path, canonical);
        assert!(!rows[0].pinned);
    }

    #[test]
    fn rejects_relative_and_non_directory_paths() {
        let temp = tempfile::tempdir().unwrap();
        let host = test_host(temp.path());
        let file = temp.path().join("not-a-dir");
        fs::write(&file, "x").unwrap();
        let file_path = file.to_string_lossy().into_owned();

        for bad in [".", "relative/project", file_path.as_str()] {
            assert!(matches!(
                host.project_opened(bad.to_owned()),
                Err(ApiError::InvalidArgument(_))
            ));
            assert!(matches!(
                host.project_set_pinned(bad.to_owned(), true),
                Err(ApiError::InvalidArgument(_))
            ));
            assert!(matches!(
                host.project_set_pinned(bad.to_owned(), false),
                Err(ApiError::InvalidArgument(_))
            ));
        }

        assert!(host.projects_list().unwrap().is_empty());
    }

    #[test]
    fn allows_unpinning_deleted_folder() {
        let temp = tempfile::tempdir().unwrap();
        let host = test_host(temp.path());
        let folder = temp.path().join("deleted");
        fs::create_dir(&folder).unwrap();
        let canonical = fs::canonicalize(&folder)
            .unwrap()
            .to_string_lossy()
            .into_owned();

        host.project_set_pinned(canonical.clone(), true).unwrap();
        fs::remove_dir(&folder).unwrap();

        assert!(matches!(
            host.project_opened(canonical.clone()),
            Err(ApiError::FolderMissing { .. })
        ));
        assert!(matches!(
            host.project_set_pinned(canonical.clone(), true),
            Err(ApiError::FolderMissing { .. })
        ));

        host.project_set_pinned(canonical.clone(), false).unwrap();
        let rows = host.projects_list().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].folder_path, canonical);
        assert!(!rows[0].pinned);
        assert!(!rows[0].exists);

        host.project_dismiss(canonical.clone()).unwrap();
        let rows = host.projects_list().unwrap();
        assert!(rows[0].dismissed_at.is_some());
    }
}
