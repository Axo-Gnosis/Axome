use crate::windows::{OpenTarget, QuitRequest, Windows};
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
pub fn window_generation(
    window: WebviewWindow,
    windows: State<'_, Windows>,
) -> Result<String, ApiError> {
    windows
        .generation(window.label())
        .map_err(ApiError::Internal)
}

#[tauri::command]
pub fn window_close_state(
    window: WebviewWindow,
    windows: State<'_, Windows>,
    generation: String,
    closing: bool,
) -> bool {
    windows.close_state(window.label(), &generation, closing)
}

#[tauri::command]
pub async fn window_quit_wait(
    window: WebviewWindow,
    windows: State<'_, Windows>,
    generation: String,
    previous: Option<QuitRequest>,
) -> Result<Option<QuitRequest>, ApiError> {
    windows
        .wait_for_quit(window.label(), &generation, previous)
        .await
        .map_err(ApiError::Internal)
}

#[tauri::command]
pub fn window_quit_focus(
    window: WebviewWindow,
    windows: State<'_, Windows>,
    generation: String,
    attempt: u64,
) -> Result<(), ApiError> {
    if windows.quit_pending(window.label(), &generation, attempt) {
        window
            .unminimize()
            .and_then(|_| window.show())
            .and_then(|_| window.set_focus())
            .map_err(|error| ApiError::Internal(error.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub fn window_quit_vote(
    window: WebviewWindow,
    windows: State<'_, Windows>,
    generation: String,
    request: QuitRequest,
    approve: bool,
) {
    if windows.vote(window.label(), &generation, request, approve) {
        window.app_handle().exit(0);
    }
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
