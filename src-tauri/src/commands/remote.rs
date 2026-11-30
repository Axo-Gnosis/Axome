use crate::{app_state::AppState, router::RemoteStatus};
use axome_core::errors::ApiError;
use axome_protocol::settings::RemoteSettings;

const REMOTE_IN_USE: &str = "Cannot rename or remove this remote while a window is using it, an open is pending, or a worktree is reserved.";

#[tauri::command]
pub async fn pair_remote(
    state: tauri::State<'_, AppState>,
    link: String,
    name: String,
) -> Result<RemoteSettings, ApiError> {
    state.router.pair_remote(&link, &name, false).await
}

#[tauri::command]
pub async fn repair_remote(
    state: tauri::State<'_, AppState>,
    link: String,
    name: String,
) -> Result<RemoteSettings, ApiError> {
    state.router.pair_remote(&link, &name, true).await
}

/// This desktop's identity fingerprint, which servers list in `authorized_keys`.
#[tauri::command]
pub async fn remote_client_fingerprint(
    state: tauri::State<'_, AppState>,
) -> Result<String, ApiError> {
    state.router.client_fingerprint().await
}

#[tauri::command]
pub async fn remote_status(
    state: tauri::State<'_, AppState>,
    server: String,
) -> Result<RemoteStatus, ApiError> {
    state.router.remote_status(&server).await
}

#[tauri::command]
pub async fn rename_remote(
    state: tauri::State<'_, AppState>,
    server: String,
    name: String,
) -> Result<(), ApiError> {
    if state.windows.remote_claimed(&server) {
        return Err(ApiError::InvalidArgument(REMOTE_IN_USE.into()));
    }
    state.router.change_remote(&server, Some(&name)).await
}

#[tauri::command]
pub async fn remove_remote(
    state: tauri::State<'_, AppState>,
    server: String,
) -> Result<(), ApiError> {
    if state.windows.remote_claimed(&server) {
        return Err(ApiError::InvalidArgument(REMOTE_IN_USE.into()));
    }
    state.router.change_remote(&server, None).await
}
