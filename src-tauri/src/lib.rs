mod app_state;
pub mod commands;
pub mod deep_links;
mod gdk_env;
pub mod pipe;
pub mod service;
mod windows;

use crate::deep_links::{deep_link_arg, launch_path_args};
use app_state::AppState;
use std::path::Path;
use std::sync::Arc;
use tauri::{Emitter, Manager};
use windows::WindowCoordinatorService;

pub type EventSink<T> = Arc<dyn Fn(T) -> Result<(), String> + Send + Sync>;

pub fn run(invoke_handler: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static) {
    let nvidia_gl_quirk = gdk_env::configure();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "axome_lib=info,axome_client=info".into()),
        )
        .init();

    tracing::info!("Axome starting up");
    if nvidia_gl_quirk {
        tracing::info!(
            "NVIDIA GPU on Wayland: set GDK_GL=always to avoid explicit-sync startup failure"
        );
    }

    let app = tauri::Builder::default()
        // Keep this first: it forwards URL launches to the deep-link plugin,
        // which routes them before this callback runs.
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            let state = app.state::<AppState>();
            // The plugin already opened workspace links. Pairing links are
            // queued separately and need a visible workbench to claim them.
            let link = deep_link_arg(&argv);
            if argv.iter().skip(1).any(|arg| arg == "--show")
                || link
                    .as_ref()
                    .is_some_and(|url| url.scheme() == "axome-pair")
            {
                if let Err(error) = state.windows.show_workbench(app) {
                    tracing::error!(%error, "Failed to show workbench");
                }
                return;
            }
            if link.is_some() {
                return;
            }
            let paths = launch_path_args(&argv, Some(Path::new(&cwd)));
            if paths.is_empty() {
                if let Err(error) = state.windows.create_workbench_window(app, None) {
                    tracing::error!("Failed to create window for second launch: {error}");
                }
            } else {
                for path in paths {
                    if let Err(error) = state.windows.route_open_path(app, &path) {
                        tracing::error!(%path, %error, "External open request refused");
                    }
                }
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(deep_links::DeepLinks::default())
        .manage(Arc::new(pipe::Pipes::default()))
        .on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Started {
                webview.state::<Arc<pipe::Pipes>>().revoke(webview.label());
                webview
                    .state::<AppState>()
                    .windows
                    .mark_loading(webview.label());
            }
        })
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                window.state::<Arc<pipe::Pipes>>().revoke(window.label());
            }
        })
        .setup(|app| {
            let handle = app.handle().clone();
            let dirs = axome_protocol::local::HostDirs::from_env()?;
            let state = AppState::new(app.handle(), &dirs);
            app.manage(Arc::new(service::LocalService::new(
                dirs,
                Arc::new(move |status| {
                    handle
                        .emit("local-service-status", status)
                        .map_err(|e| e.to_string())
                }),
            )));
            let manifest = WindowCoordinatorService::load_manifest(&state.manifest_path)?;
            app.manage(state);
            let state = app.state::<AppState>();
            let windows = &state.windows;

            for entry in manifest.windows {
                windows
                    .create_workbench_window(app.handle(), Some(entry))
                    .map_err(std::io::Error::other)?;
            }

            let argv: Vec<String> = std::env::args().collect();
            let cwd = std::env::current_dir().ok();
            // The deep-link plugin owns lone URL launches; argv routing here
            // would open the same workspace twice.
            if deep_link_arg(&argv).is_none() {
                for path in launch_path_args(&argv, cwd.as_deref()) {
                    match windows.route_open_path(app.handle(), &path) {
                        Ok(()) => tracing::info!("First-launch argv opened path: {path}"),
                        Err(error) => tracing::error!(%path, %error, "Launch open request refused"),
                    }
                }
            }
            // Before the blank-window fallback: a workspace link opens its own.
            deep_links::init(app.handle()).map_err(std::io::Error::other)?;

            // Routing creates windows for argv targets; only fall back to a
            // blank window when neither restore nor argv produced one.
            if windows.window_count() == 0 {
                windows
                    .create_workbench_window(app.handle(), None)
                    .map_err(std::io::Error::other)?;
            }

            tracing::info!("AppState initialized");

            Ok(())
        })
        .invoke_handler(invoke_handler)
        .build(tauri::tauri_build_context!())
        .expect("error building Axome");

    app.run(|app_handle, event| match event {
        tauri::RunEvent::ExitRequested { .. } => {
            let state = app_handle.state::<AppState>();
            state.windows.request_exit();
            state.windows.wait_for_cleanup();
            if let Err(error) = state.windows.save_manifest(&state.manifest_path) {
                tracing::error!("Failed to save window manifest on exit: {error}");
            }
        }
        tauri::RunEvent::Exit => {
            let state = app_handle.state::<AppState>();
            state.windows.wait_for_cleanup();
        }
        _ => {}
    });
}
