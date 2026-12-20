//! Desktop carrier contract (all commands are scoped to the invoking window):
//!
//! - `invoke('pipe_open', { messages, mode })` returns an opaque connection ID string.
//!   `bootstrap` can start the service on launch; `discover` only reconnects.
//!   After a requested quit, only explicit `retry` can start it again.
//!   `messages` is a `Channel<string>` of JSON: `{"event":EventFrame}`,
//!   `{"id":number,"response":{"Ok":Reply}}` or `{"id":number,"response":{"Err":WireError}}`,
//!   then `{"closed":{}}` once, or `{"closed":{"reason":"quit"}}` when the service
//!   quit on request (the app then requests consent to exit). No hello or heartbeat.
//!   Opening again, reloading or destroying the window revokes the old connection
//!   and all its streams. Reject outstanding calls on close.
//! - `invoke('pipe_send', { text })` queues `JSON.stringify({id, host?, request})`.
//!   Replies arrive on `messages`, not the invoke promise. A call that never got the service's
//!   reply (the local connection failed) is `internal` with the transport message.
//! - `invoke('pipe_stream_open', { open, frames })` returns a numeric stream ID.
//!   `open` is `JSON.stringify({host?, open: Open})`; `frames` is a
//!   `Channel<ArrayBuffer>` of `[tag][body]` (0 JSON, 1 raw). An empty buffer
//!   marks EOF, including local close, and the channel is dropped.
//! - `invoke('pipe_stream_send', frame, {headers: {'x-axome-stream': String(stream)}})`
//!   writes one `[tag][body]` Uint8Array. Await writes in order. The raw body
//!   occupies the entire invoke payload, so the u32 stream ID is a header.
//! - `invoke('pipe_stream_close', { stream })` idempotently detaches that stream.

use crate::{
    pipe::Pipes,
    service::{ConnectMode, LocalService},
    windows,
};
use axome_protocol::errors::ApiError;
use std::sync::Arc;
use tauri::{
    ipc::{Channel, InvokeBody, InvokeResponseBody, Request},
    Manager, State, Window,
};

#[tauri::command]
pub async fn pipe_open(
    window: Window,
    state: State<'_, Arc<Pipes>>,
    messages: Channel<String>,
    mode: ConnectMode,
) -> Result<String, ApiError> {
    let app = window.app_handle().clone();
    if mode == ConnectMode::Retry && app.state::<windows::Windows>().quitting() {
        return Err(ApiError::Service("Quit is in progress".into()));
    }
    let service = app.state::<Arc<LocalService>>().inner().clone();
    state
        .open(
            window.label().to_owned(),
            service,
            mode,
            Arc::new(move |text| messages.send(text).map_err(|error| error.to_string())),
            move || windows::request_quit(&app),
        )
        .await
}

#[tauri::command]
pub async fn pipe_send(
    window: Window,
    state: State<'_, Arc<Pipes>>,
    text: String,
) -> Result<(), ApiError> {
    state.send(window.label(), &text)
}

#[tauri::command]
pub async fn pipe_stream_open(
    window: Window,
    state: State<'_, Arc<Pipes>>,
    open: String,
    frames: Channel<InvokeResponseBody>,
) -> Result<u32, ApiError> {
    state
        .stream_open(
            window.label(),
            &open,
            Arc::new(move |bytes| {
                frames
                    .send(InvokeResponseBody::Raw(bytes))
                    .map_err(|error| error.to_string())
            }),
        )
        .await
}

#[tauri::command]
pub async fn pipe_stream_send(
    window: Window,
    state: State<'_, Arc<Pipes>>,
    frame: Request<'_>,
) -> Result<(), ApiError> {
    let stream = frame
        .headers()
        .get("x-axome-stream")
        .and_then(|value| value.to_str().ok()?.parse::<u32>().ok())
        .ok_or_else(|| ApiError::InvalidArgument("Expected x-axome-stream header".into()))?;
    let InvokeBody::Raw(bytes) = frame.body() else {
        return Err(ApiError::InvalidArgument(
            "Expected a binary stream frame".into(),
        ));
    };
    state.stream_send(window.label(), stream, bytes).await
}

#[tauri::command]
pub fn pipe_stream_close(window: Window, state: State<'_, Arc<Pipes>>, stream: u32) {
    state.stream_close(window.label(), stream);
}
