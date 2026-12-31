pub mod app;
pub mod browser;
pub mod dnd;
pub mod folders;
pub mod local_service;
pub mod pipe;
pub mod window;

fn require_local(path: &str) -> Result<(), axome_protocol::errors::ApiError> {
    if !std::path::Path::new(path).is_absolute() {
        return Err(axome_protocol::errors::ApiError::InvalidArgument(
            "Expected an absolute local path".into(),
        ));
    }
    Ok(())
}

#[macro_export]
macro_rules! invoke_handler {
    () => {{
        use $crate::commands::*;
        tauri::generate_handler![
            $crate::deep_links::deep_link_take,
            app::clipboard_copy_files,
            app::clipboard_read_files,
            app::file_reveal,
            app::open_path,
            pipe::pipe_open,
            pipe::pipe_send,
            pipe::pipe_stream_open,
            pipe::pipe_stream_send,
            pipe::pipe_stream_close,
            local_service::local_service_status,
            local_service::local_service_restart,
            window::window_create,
            window::window_ready,
            window::window_generation,
            window::window_close_state,
            window::window_quit_focus,
            window::window_quit_wait,
            window::window_quit_vote,
            window::window_open_target_finished,
            dnd::dnd_save_dropped_bytes,
            folders::folder_select_directory,
            folders::folder_open_in_terminal,
            browser::browser_view_ensure,
            browser::browser_view_set_bounds,
            browser::browser_view_navigate,
            browser::browser_view_back,
            browser::browser_view_forward,
            browser::browser_view_reload,
            browser::browser_view_set_color_scheme,
            browser::browser_view_toggle_devtools,
            browser::browser_view_telemetry,
            browser::browser_view_close,
            browser::browser_view_sync_theme,
        ]
    }};
}
