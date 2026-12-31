use std::sync::Arc;

use axome_protocol::browser::{BrowserColorScheme, BrowserTelemetry, BrowserThemeSync};
use axome_protocol::errors::ApiError;
use tauri::{AppHandle, State, Window};

use crate::browser::{BrowserViewBounds, BrowserViewState, BrowserViews};

#[tauri::command]
pub async fn browser_view_ensure(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
    url: String,
    bounds: BrowserViewBounds,
    visible: bool,
    color_scheme: BrowserColorScheme,
    reload_if_existing: Option<bool>,
) -> Result<BrowserViewState, ApiError> {
    views.ensure_view(
        &window,
        id,
        &url,
        bounds,
        visible,
        color_scheme,
        reload_if_existing.unwrap_or(false),
    )
}

#[tauri::command]
pub async fn browser_view_set_bounds(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
    bounds: BrowserViewBounds,
    visible: bool,
) -> Result<(), ApiError> {
    views.set_bounds(&window, &id, bounds, visible)
}

#[tauri::command]
pub async fn browser_view_navigate(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
    url: String,
) -> Result<(), ApiError> {
    views.navigate_view(&window, &id, &url)
}

#[tauri::command]
pub async fn browser_view_back(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
) -> Result<(), ApiError> {
    views.go_back(&window, &id)
}

#[tauri::command]
pub async fn browser_view_forward(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
) -> Result<(), ApiError> {
    views.go_forward(&window, &id)
}

#[tauri::command]
pub async fn browser_view_reload(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
) -> Result<(), ApiError> {
    views.reload_view(&window, &id)
}

#[tauri::command]
pub async fn browser_view_set_color_scheme(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
    scheme: BrowserColorScheme,
) -> Result<(), ApiError> {
    views.set_color_scheme(&window, &id, scheme)
}

#[tauri::command]
pub async fn browser_view_toggle_devtools(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
) -> Result<bool, ApiError> {
    views.toggle_devtools(&window, &id)
}

#[tauri::command]
pub async fn browser_view_telemetry(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
    clear: bool,
) -> Result<BrowserTelemetry, ApiError> {
    views.telemetry(&window, &id, clear)
}

#[tauri::command]
pub async fn browser_view_close(
    window: Window,
    views: State<'_, Arc<BrowserViews>>,
    id: String,
) -> Result<(), ApiError> {
    views.close_view(&window, &id)
}

#[tauri::command]
pub async fn browser_view_sync_theme(
    app: AppHandle,
    views: State<'_, Arc<BrowserViews>>,
    theme: BrowserThemeSync,
) -> Result<(), ApiError> {
    views.sync_theme(&app, theme);
    Ok(())
}
