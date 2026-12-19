use super::runs::view_subscriber;
use crate::app_state::AppState;
use axome_protocol::errors::ApiError;
use axome_protocol::{pty::PtyReplay, rpc::PtyCursor};

#[tauri::command]
pub async fn shell_start(
    run_id: String,
    folder_path: String,
    preset: Option<String>,
    cols: u16,
    rows: u16,
    view_id: String,
    delivery: tauri::ipc::Channel<PtyReplay>,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
) -> Result<u64, ApiError> {
    let subscriber = view_subscriber(&state, &window, view_id, PtyCursor::default(), delivery)?;
    state
        .router
        .shell_start(run_id, folder_path, preset, cols, rows, subscriber)
        .await
}
