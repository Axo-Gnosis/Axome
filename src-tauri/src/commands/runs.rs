use crate::{app_state::AppState, host_events::channel_sink};
use axome_core::{
    errors::ApiError,
    services::pty::{PtySubscriber, PtyView, PtyViewSubscriber},
};
use axome_protocol::pty::{PtyEvent, PtyKind};
use tauri::{ipc::Channel, State, WebviewWindow};

pub(super) fn view_subscriber(
    state: &AppState,
    window: &WebviewWindow,
    view_id: String,
    output: Channel<Vec<u8>>,
    events: Channel<PtyEvent>,
) -> Result<PtyViewSubscriber, ApiError> {
    if view_id.is_empty() {
        return Err(ApiError::InvalidArgument(
            "Terminal view ID cannot be empty".into(),
        ));
    }
    let window = state.windows.terminal_document(window.label())?;
    Ok(PtyViewSubscriber {
        view: PtyView {
            window,
            id: view_id,
        },
        subscriber: PtySubscriber {
            output: channel_sink(output),
            events: channel_sink(events),
        },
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
    output: Channel<Vec<u8>>,
    events: Channel<PtyEvent>,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<u64, ApiError> {
    let subscriber = view_subscriber(&state, &window, view_id, output, events)?;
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
