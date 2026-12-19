pub mod app;
pub mod chat;
pub mod dnd;
pub mod files;
pub mod folders;
pub mod git;
pub mod local_service;
pub mod lsp;
pub mod pipe;
pub mod remote;
pub mod runs;
pub mod settings;
pub mod shells;
pub mod shortcuts;
pub mod tasks;
pub mod window;

use crate::app_state::AppState;
use axome_protocol::errors::ApiError;
use axome_protocol::settings::SettingsFileResult;
use tauri_plugin_opener::OpenerExt;

pub(super) fn open_file(
    app: &tauri::AppHandle,
    result: SettingsFileResult,
    what: &str,
) -> Result<SettingsFileResult, ApiError> {
    app.opener()
        .open_path(result.path.clone(), None::<&str>)
        .map_err(|error| {
            ApiError::Internal(format!("Failed to open {what} {}: {error}", result.path))
        })?;
    Ok(result)
}

/// Host-global operations run on the paired service for a folder URI, otherwise on the local service.
fn target_server(folder_path: Option<&str>) -> Result<Option<String>, ApiError> {
    use crate::router::Target;
    match folder_path {
        Some(path) => match Target::parse(path)? {
            Target::Remote { server, .. } => Ok(Some(server.to_owned())),
            Target::Local(_) => Ok(None),
        },
        None => Ok(None),
    }
}

macro_rules! forward_command {
    (#[route($route:ident)] FolderClaim => $($row:tt)*) => {};
    (#[route($route:ident)] FolderRelease => $($row:tt)*) => {};
    (#[route($route:ident)] FilesWatchDirs => $($row:tt)*) => {};
    (#[route($route:ident)] GitWatch => $($row:tt)*) => {};
    (#[route($route:ident)] GitWorktree => $($row:tt)*) => {};
    (#[route($route:ident)] ShellStart => $($row:tt)*) => {};
    (#[route($route:ident)] TasksStart => $($row:tt)*) => {};
    (#[route($route:ident)] LspStart => $($row:tt)*) => {};
    (#[route($route:ident)] AppRuntimeInfo => $($row:tt)*) => {};
    (#[route($route:ident)] ActiveWorkList => $($row:tt)*) => {};
    (#[route($route:ident)] RunStatus => $($row:tt)*) => {};
    (#[route(connection)] $($row:tt)*) => {};
    (#[route(server)] $variant:ident => $method:ident(
        $($argument:ident: $argument_type:ty),* $(,)?
    ) -> $return_type:ty;) => {
        #[tauri::command]
        pub async fn $method(
            $($argument: $argument_type,)*
            folder_path: Option<String>,
            state: tauri::State<'_, AppState>,
        ) -> Result<$return_type, ApiError> {
            state
                .router
                .$method(target_server(folder_path.as_deref())?, $($argument),*)
                .await
        }
    };
    (#[route($route:ident)] $variant:ident => $method:ident(
        $($argument:ident: $argument_type:ty),* $(,)?
    ) -> $return_type:ty;) => {
        #[tauri::command]
        pub async fn $method(
            $($argument: $argument_type,)*
            state: tauri::State<'_, AppState>,
        ) -> Result<$return_type, ApiError> {
            state.router.$method($($argument),*).await
        }
    };
}

macro_rules! forward_commands {
    (
        $(
            #[route($route:ident)]
            $variant:ident => $method:ident(
                $($argument:ident: $argument_type:ty),* $(,)?
            ) -> $return_type:ty;
        )*
    ) => {
        $(
            forward_command! {
                #[route($route)]
                $variant => $method($($argument: $argument_type),*) -> $return_type;
            }
        )*
    };
}

axome_protocol::axome_rpc_ops!(forward_commands);

/// Expands to the Tauri invoke handler for every command.
#[macro_export]
macro_rules! invoke_handler {
    () => {{
        use $crate::commands::*;
        tauri::generate_handler![
            $crate::deep_links::deep_link_take,
            remote::pair_remote,
            remote::repair_remote,
            remote::remote_client_fingerprint,
            remote::remote_status,
            remote::remote_reconnect,
            remote::rename_remote,
            remote::remove_remote,
            files::file_read_stream,
            files::file_read_stream_cancel,
            files::file_read_bytes,
            files::file_watch,
            // Projects & global active work commands
            projects_list,
            project_add,
            project_remove,
            project_touch,
            project_menu_config,
            remote::active_work_list,
            remote::active_work_servers,
            // Activity map commands
            activity_map_get,
            session_index_get,
            session_index_refresh,
            session_index_set_archived,
            session_index_set_pinned,
            // Chat commands
            chat::chat_attach,
            chat::chat_detach,
            chat_models,
            chat_create,
            chat_prompt,
            chat_steer,
            chat_follow_up,
            chat_withdraw,
            chat_send_now,
            chat_abort,
            chat_close,
            chat_resume,
            chat_answer,
            chat_dismiss,
            chat_run_command,
            chat_resolve_link,
            chat_navigate,
            chat_select_branch,
            chat_fork,
            chat_background,
            chat_kill_job,
            chat_resume_wakes,
            chat_watch_job,
            chat_context_details,
            chat_local_files,
            chat_set_agent,
            chat_set_mode,
            chat_set_title,
            chat_regenerate_title,
            chat_keyword_matches,
            chat_accept_result,
            chat_revise_result,
            chat_accept_plan,
            chat_changes,
            chat_change_diff,
            chat_nested_calls,
            // App commands
            app::clipboard_copy_files,
            app::clipboard_read_files,
            app_state_get,
            app_state_put,
            app_state_delete,
            app::app_runtime_info,
            app::service_runtime_info,
            pipe::pipe_open,
            pipe::pipe_send,
            pipe::pipe_stream_open,
            pipe::pipe_stream_send,
            pipe::pipe_stream_close,
            local_service::service_status,
            local_service::local_service_retry,
            local_service::local_service_restart,
            local_service::local_service_stop,
            server_config_get,
            server_config_set_network,
            pairing_create,
            // Window commands
            window::window_create,
            window::window_ready,
            window::window_set_open_folders,
            window::window_open_target_finished,
            window::window_claim_file,
            window::window_release_file,
            // Integration commands
            integrations_get_catalog,
            integrations_get_grammars,
            integrations_reload,
            // Environment commands
            environment_reload,
            // Config schema commands (drives Monaco autocomplete for .axome/*.json)
            config_schemas_list,
            // Drag and drop commands
            dnd::dnd_save_dropped_bytes,
            // Folder commands
            folders::folder_select_directory,
            folder_resolve,
            folder_list_entries,
            folder_path_root,
            folder_home,
            folder_working_directory,
            folders::folder_open_in_terminal,
            folders::folder_claim,
            folders::folder_release,
            // Settings commands
            settings_get,
            settings_get_effective,
            settings::settings_open_global_file,
            settings::axo_open_models_file,
            axo_providers,
            axo_model_policy_set,
            axo_model_policy_edit,
            axo_model_policy_preview,
            axo_provider_models,
            axo_provider_relist,
            axo_models,
            axo_provider_set_key,
            axo_provider_remove,
            axo_models_refresh,
            axo_usage,
            axo_usage_refresh,
            axo_login_start,
            axo_pi_sign_in_options,
            axo_pi_sign_in_start,
            axo_extensions_get,
            axo_extensions_set_enabled,
            axo_project_extensions_set_enabled,
            axo_extension_retry,
            axo_extension_reload,
            axo_extension_install_dependencies,
            axo_extension_inspect,
            axo_extension_stage_discard,
            axo_extension_install,
            axo_extension_rollback,
            axo_extension_uninstall,
            axo_extensions_memory,
            axo_extensions_check_bun,
            axo_login_submit,
            axo_login_status,
            axo_login_cancel,
            axo_keywords,
            axo_web_tools_status,
            memory_status,
            memory_captures,
            memory_capture_revert,
            memory_folder,
            memory_retry_download,
            memory_ensure_bank,
            predict_complete,
            predict_status,
            predict_reset,
            predict_seed,
            axo_search_key_set,
            axo_search_key_remove,
            axo_docs_refresh,
            axo_docs_remove,
            settings_set_axo,
            settings_open_folder_file,
            settings_set_window,
            settings_set_typography,
            settings_set_nix,
            settings_set_memory,
            settings_set_predict,
            settings_set_formatting,
            settings_set_shell_config,
            // Shortcut commands
            shortcuts_get_global,
            shortcuts_set_global,
            shortcuts::shortcuts_open_global_file,
            // Formatter commands
            formatting_format,
            formatting_list_formatters,
            // Task commands (folder-scoped .axome/tasks.jsonc)
            tasks_list,
            tasks::tasks_start,
            // Notes commands
            notes_list,
            notes_save,
            notes_archive,
            notes_delete,
            notes_resolve_attachment,
            notes_rename_tag,
            // Nix environment commands
            nix_detect,
            nix_select,
            nix_evaluate,
            nix_clear,
            nix_lint,
            // File commands
            app::file_reveal,
            file_read,
            file_stat,
            file_write,
            file_create_dir,
            file_rename,
            file_delete,
            file_paste,
            file_paste_collisions,
            files_read_dir,
            files_list_paths,
            files::files_watch_dirs,
            // Git commands
            git_get_summary,
            git_get_brief,
            git::git_watch,
            git_get_graph,
            git_get_branch_commits,
            git_get_commit_detail,
            diff_get_file,
            diff_get_patch,
            // Git write commands
            git_paths,
            git_get_full_patch,
            git_get_path_patch,
            git_get_quick_diff_data,
            git_stage_file_content,
            git_commit,
            git_undo_last_commit,
            git_remote,
            git_stash,
            git_stash_count,
            git_stash_list,
            git_stash_files,
            git_show_file,
            git_init,
            git_clone_in_place,
            // Git branch commands
            git_list_branches,
            git_list_remotes,
            git_list_tags,
            git_tag,
            git_remote_config,
            git_history,
            git_diff_range,
            git_merged_branches,
            git_branch,
            git_sequencer,
            git_conflicts,
            git_worktree_list,
            git_worktree_default_path,
            git::git_worktree,
            // LSP commands
            lsp_list_servers,
            lsp_set_server_config,
            lsp::lsp_start,
            lsp::lsp_send,
            lsp_stop,
            // Shell commands
            shells::shell_start,
            shell_list,
            shell_list_for_folder,
            // Run commands
            list_completed_terminals,
            terminal_action,
            runs::pty_attach_view,
            runs::pty_detach_view,
            runs::run_write,
            runs::run_resize,
        ]
    }};
}
