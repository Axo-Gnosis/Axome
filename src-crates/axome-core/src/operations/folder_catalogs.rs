use crate::errors::ApiError;
use crate::events::HostEvent;
use crate::host::Host;
use crate::services::app_state_kv::AppStateKvService;
use crate::services::folders::{resolve_folder, split_remote_path};
use axome_protocol::folder::SavedProject;
use rusqlite::Connection;

pub(super) const SAVED_PROJECTS_KEY: &str = "saved_projects";

impl Host {
    pub fn projects_list(&self) -> Result<Vec<SavedProject>, ApiError> {
        read_projects(self.db.read().conn())
    }

    pub fn project_add(&self, path: String) -> Result<Vec<SavedProject>, ApiError> {
        self.upsert_project(path, false)
    }

    pub fn project_touch(&self, path: String) -> Result<Vec<SavedProject>, ApiError> {
        self.upsert_project(path, true)
    }

    fn upsert_project(&self, path: String, touch: bool) -> Result<Vec<SavedProject>, ApiError> {
        let normalized = catalog_path(&path)?;
        self.update_projects(|projects| {
            let now = chrono::Utc::now().timestamp_millis();
            if let Some(project) = projects
                .iter_mut()
                .find(|p| p.path == normalized || p.path == path)
            {
                if !touch {
                    return false;
                }
                project.last_opened_at = now;
            } else {
                projects.push(SavedProject {
                    path: normalized,
                    added_at: now,
                    last_opened_at: now,
                });
            }
            true
        })
    }

    pub fn project_remove(&self, path: String) -> Result<Vec<SavedProject>, ApiError> {
        let normalized = catalog_path(&path)?;
        self.update_projects(|projects| {
            let count = projects.len();
            projects.retain(|project| project.path != normalized && project.path != path);
            projects.len() != count
        })
    }

    fn update_projects(
        &self,
        update: impl FnOnce(&mut Vec<SavedProject>) -> bool,
    ) -> Result<Vec<SavedProject>, ApiError> {
        let db = self.db.write();
        let mut projects = read_projects(db.conn())?;
        if update(&mut projects) {
            AppStateKvService::put_json(db.conn(), SAVED_PROJECTS_KEY, &projects)
                .map_err(ApiError::Database)?;
            self.emit(HostEvent::ProjectsChanged(projects.clone()));
        }
        Ok(projects)
    }
}

fn read_projects(conn: &Connection) -> Result<Vec<SavedProject>, ApiError> {
    AppStateKvService::get_json(conn, SAVED_PROJECTS_KEY)
        .map(Option::unwrap_or_default)
        .map_err(ApiError::Database)
}

fn catalog_path(path: &str) -> Result<String, ApiError> {
    if split_remote_path(path)?.is_some() {
        return Ok(path.to_owned());
    }
    Ok(resolve_folder(path)
        .map(|folder| folder.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned()))
}
