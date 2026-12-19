use crate::windows::WindowCoordinatorService;
use axome_protocol::local::HostDirs;
use std::path::PathBuf;
use std::sync::Arc;

pub struct AppState {
    pub manifest_path: PathBuf,
    pub windows: Arc<WindowCoordinatorService>,
}

pub fn is_dev_app(app: &tauri::AppHandle) -> bool {
    app.config().identifier.ends_with(".debug")
}

impl AppState {
    pub fn new(app_handle: &tauri::AppHandle, dirs: &HostDirs) -> Self {
        let manifest_path = dirs.data.join("desktop").join(if is_dev_app(app_handle) {
            "windows-dev.json"
        } else {
            "windows.json"
        });
        Self {
            manifest_path,
            windows: Arc::new(WindowCoordinatorService::new()),
        }
    }
}
