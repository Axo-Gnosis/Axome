use crate::windows::document::{RunView, RunViewSubscriber};
use crate::{app_state::AppState, host_events::channel_sink};
use axome_protocol::errors::ApiError;
use axome_protocol::{
    pty::{PtyKind, PtyReplay},
    rpc::PtyCursor,
};
use tauri::{ipc::Channel, State, WebviewWindow};

pub(super) fn view_subscriber(
    state: &AppState,
    window: &WebviewWindow,
    view_id: String,
    cursor: PtyCursor,
    delivery: Channel<PtyReplay>,
) -> Result<RunViewSubscriber, ApiError> {
    if view_id.is_empty() {
        return Err(ApiError::InvalidArgument(
            "Terminal view ID cannot be empty".into(),
        ));
    }
    let window = state.windows.terminal_document(window.label())?;
    Ok(RunViewSubscriber {
        view: RunView {
            window,
            id: view_id,
        },
        cursor,
        sink: channel_sink(delivery),
    })
}

#[tauri::command]
pub async fn pty_attach_view(
    run_id: String,
    folder_path: String,
    terminal: PtyKind,
    view_id: String,
    cols: u16,
    rows: u16,
    cursor: PtyCursor,
    delivery: Channel<PtyReplay>,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<u64, ApiError> {
    let subscriber = view_subscriber(&state, &window, view_id, cursor, delivery)?;
    state
        .router
        .pty_attach_view(run_id, folder_path, terminal, cols, rows, subscriber)
        .await
}

#[tauri::command]
pub async fn pty_detach_view(
    run_id: String,
    attachment_token: u64,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state
        .router
        .pty_detach_view(run_id, window.label().to_owned(), attachment_token)
        .await
}

#[tauri::command]
pub async fn run_write(
    run_id: String,
    attachment_token: u64,
    data: Vec<u8>,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state
        .router
        .run_write(run_id, window.label().to_owned(), attachment_token, data)
        .await
}

#[tauri::command]
pub async fn run_resize(
    run_id: String,
    attachment_token: u64,
    cols: u16,
    rows: u16,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), ApiError> {
    state
        .router
        .run_resize(
            run_id,
            window.label().to_owned(),
            attachment_token,
            cols,
            rows,
        )
        .await
}
