use crate::windows::{OpenTarget, Windows};
use axome_protocol::errors::ApiError;
use tauri::{AppHandle, Manager, State, WebviewWindow};

#[tauri::command]
pub fn window_create(app: AppHandle, windows: State<'_, Windows>) -> Result<String, ApiError> {
    windows
        .create_workbench_window(&app, None)
        .map(|window| window.label().to_owned())
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub fn window_ready(window: WebviewWindow, windows: State<'_, Windows>) -> Result<(), ApiError> {
    windows
        .mark_ready(window.label(), window.app_handle())
        .map_err(ApiError::Internal)
}

#[tauri::command]
pub fn window_open_target_finished(
    window: WebviewWindow,
    target: OpenTarget,
    windows: State<'_, Windows>,
) -> Result<(), ApiError> {
    windows
        .open_target_finished(window.label(), &target)
        .map_err(ApiError::InvalidArgument)
}
