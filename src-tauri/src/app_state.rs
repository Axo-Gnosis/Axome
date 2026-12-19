use crate::host_events::desktop_event_sink;
use crate::router::WorkspaceRouter;
use crate::windows::WindowCoordinatorService;
use axome_protocol::local::HostDirs;
use std::path::PathBuf;
use std::sync::Arc;

pub struct AppState {
    pub manifest_path: PathBuf,
    pub router: WorkspaceRouter,
    pub windows: Arc<WindowCoordinatorService>,
}

pub fn is_dev_app(app: &tauri::AppHandle) -> bool {
    app.config().identifier.ends_with(".debug")
}

impl AppState {
    pub fn new(app_handle: &tauri::AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let windows = Arc::new(WindowCoordinatorService::new());
        let events = desktop_event_sink(app_handle.clone(), Arc::clone(&windows));
        let dirs = HostDirs::from_env()?;
        let manifest_path = dirs.data.join("desktop").join(if is_dev_app(app_handle) {
            "windows-dev.json"
        } else {
            "windows.json"
        });
        let router = WorkspaceRouter::with_events(dirs, events);
        Ok(Self {
            manifest_path,
            router,
            windows,
        })
    }
}
