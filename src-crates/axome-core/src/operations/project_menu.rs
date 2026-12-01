use crate::errors::ApiError;
use crate::host::Host;
use crate::services::{
    env::EnvironmentService, folders::resolve_folder,
    settings_resolution::resolve_effective_settings_for_folder_path, shells,
};
use axome_protocol::folder::ProjectMenuConfig;

impl Host {
    /// Read launch definitions without claiming the folder, watching files or evaluating its environment.
    pub fn project_menu_config(&self, folder_path: String) -> Result<ProjectMenuConfig, ApiError> {
        let folder = resolve_folder(&folder_path)?;
        let effective = resolve_effective_settings_for_folder_path(&self.dirs, Some(&folder));
        let environment = EnvironmentService::current();
        let shells = shells::listing(
            &effective.settings.shell,
            environment.path(),
            &environment.detected_shell,
        );
        let (tasks, tasks_error) = match self.tasks.load(&folder) {
            Ok(tasks) => (tasks, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        Ok(ProjectMenuConfig {
            shells,
            tasks,
            tasks_error,
        })
    }
}
