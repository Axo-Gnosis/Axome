use crate::app_state::AppState;
use crate::windows::OpenTarget;
use axome_protocol::errors::ApiError;
use tauri::{AppHandle, Manager, State, WebviewWindow};

#[tauri::command]
pub fn window_create(app: AppHandle, state: State<'_, AppState>) -> Result<String, ApiError> {
    state
        .windows
        .create_workbench_window(&app, None)
        .map(|window| window.label().to_owned())
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub fn window_ready(window: WebviewWindow, state: State<'_, AppState>) -> Result<(), ApiError> {
    state
        .windows
        .mark_ready(window.label(), window.app_handle())
        .map_err(ApiError::Internal)
}

/// Project folders this window has open, for external file routing.
#[tauri::command]
pub fn window_set_open_folders(
    window: WebviewWindow,
    folders: Vec<String>,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state
        .windows
        .set_open_folders(window.label(), folders)
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub fn window_open_target_finished(
    window: WebviewWindow,
    target: OpenTarget,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state
        .windows
        .open_target_finished(window.label(), &target)
        .map_err(ApiError::InvalidArgument)
}

#[tauri::command]
pub fn window_claim_file(
    window: WebviewWindow,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state.windows.claim_file(window.label(), &file_path)
}

#[tauri::command]
pub fn window_release_file(
    window: WebviewWindow,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state.windows.release_file(window.label(), &file_path)
}
