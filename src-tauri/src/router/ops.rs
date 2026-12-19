use super::{
    remotes::merge_desktop_sections,
    runs::{Terminal, Upstream},
    target::{daemon_root_path, paste_source, paste_sources, Target, LOCAL},
    WorkspaceRouter,
};
use crate::host_events::EventSink;
use crate::windows::document::RunViewSubscriber;
use axome_protocol::errors::ApiError;
use axome_protocol::{
    pty::{CompletedTerminalItem, PtyKind, TerminalAction},
    rpc::{PtyUp, Reply, Request},
};
use std::{collections::HashMap, path::Path};

macro_rules! define_router_operation {
    (#[route(none)] ActiveWorkList => $($row:tt)*) => {};
    (#[route(path)] GitWorktreeList => $($row:tt)*) => {};
    (#[route(path)] GitWorktreeDefaultPath => $($row:tt)*) => {};
    (#[route(path)] GitWorktree => $($row:tt)*) => {};
    (#[route(path)] GitListBranches => $($row:tt)*) => {};
    (#[route(path)] GitGetBrief => $($row:tt)*) => {
        define_router_operation!(@unclaimed GitGetBrief => $($row)*);
    };
    (
        #[route(project_path)]
        FilesWatchDirs => $method:ident(
            $project_path:ident: $project_path_type:ty,
            $dirs:ident: $dirs_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            owner: String,
            $project_path: $project_path_type,
            $dirs: $dirs_type,
        ) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$project_path)?;
            let server = target.server();
            let path = Target::normalize_remote_path(target.host_path())?;
            let slot = self.inner.remember_claim(server, &path, Some((owner, $dirs)), false);
            self.inner.sync_watch_dirs(server, &slot, path).await
        }
    };
    (
        #[route(project_path)]
        GitWatch => $method:ident(
            $project_path:ident: $project_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $project_path: $project_path_type,
            owned: impl FnOnce(&Path) -> bool + Send + 'static,
        ) -> Result<$return_type, ApiError> {
            if !owned(Path::new(&$project_path)) {
                return Ok(());
            }
            let target = Target::parse(&$project_path)?;
            let server = target.server();
            let path = target.host_path();
            self.inner.remember_claim(server, path, None, true);
            self.inner
                .call_reply(
                    server,
                    Request::GitWatch {
                        project_path: path.to_owned(),
                    },
                )
                .await?
                .$method()
                .map_err(ApiError::from)
        }
    };
    (
        #[route(path)]
        FolderResolve => $method:ident($path:ident: $path_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $path: $path_type) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$path)?;
            let server = target.server();
            let path = target.host_path();
            let mut folder = self.inner
                .call_reply(
                    server,
                    Request::FolderResolve {
                        path: path.to_owned(),
                    },
                )
                .await?
                .$method()?;
            folder.path = Target::remote_uri(server, &folder.path);
            Ok(folder)
        }
    };
    (
        #[route(path)]
        FolderListEntries => $method:ident(
            $path:ident: $path_type:ty,
            $show_hidden:ident: $show_hidden_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $path: $path_type,
            $show_hidden: $show_hidden_type,
        ) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$path)?;
            let server = target.server();
            let path = target.host_path();
            // Browsing claims nothing; entries come back as remote URIs so
            // the switcher keeps navigating the same workspace.
            let mut entries = self.inner
                .call_reply(
                    server,
                    Request::FolderListEntries {
                        path: path.to_owned(),
                        show_hidden: $show_hidden,
                    },
                )
                .await?
                .$method()?;
            for entry in &mut entries {
                entry.path = Target::remote_uri(server, &entry.path);
            }
            Ok(entries)
        }
    };
    (
        #[route(path)]
        FolderPathRoot => $method:ident($path:ident: $path_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $path: $path_type) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$path)?;
            let server = target.server();
            let path = target.host_path();
            let mut root = self.inner
                .call_reply(
                    server,
                    Request::FolderPathRoot {
                        path: path.to_owned(),
                    },
                )
                .await?
                .$method()?;
            root.path = Target::remote_uri(server, &root.path);
            Ok(root)
        }
    };
    (#[route(folder_path)] ShellStart => $($row:tt)*) => {};
    (#[route(folder_path)] TasksStart => $($row:tt)*) => {};
    (#[route(folder_read)] ListCompletedTerminals => $($row:tt)*) => {};
    (#[route(folder_read)] TerminalAction => $($row:tt)*) => {};
    (
        #[route(run)]
        RunStatus => $method:ident($run_id:ident: $run_id_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $run_id: $run_id_type) -> Result<$return_type, ApiError> {
            let server = self.inner.runs.server_for(&$run_id).unwrap_or_else(|| LOCAL.to_owned());
            self.inner.call_reply(&server, Request::RunStatus { run_id: $run_id })
                .await?
                .$method()
                .map_err(ApiError::from)
        }
    };
    (
        #[route(none)]
        AppRuntimeInfo => $method:ident() -> $return_type:ty;
    ) => {
        pub async fn service_runtime_info(&self) -> Result<$return_type, ApiError> {
            self.inner.call_reply(LOCAL, Request::AppRuntimeInfo {}).await?.$method().map_err(ApiError::from)
        }
    };
    (
        #[route(folder_path)]
        FolderClaim => $method:ident($folder_path:ident: $folder_path_type:ty $(,)?) -> $return_type:ty;
    ) => {};
    (
        #[route(folder_path)]
        FolderRelease => $method:ident($folder_path:ident: $folder_path_type:ty $(,)?) -> $return_type:ty;
    ) => {};
    (#[route(connection)] $($rest:tt)*) => {};
    (
        #[route(folder_path)]
        ChatResolveLink => $method:ident(
            $folder_path:ident: $folder_path_type:ty,
            $session_id:ident: $session_id_type:ty,
            $url:ident: $url_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $folder_path: $folder_path_type,
            $session_id: $session_id_type,
            $url: $url_type,
        ) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$folder_path)?;
            let server = target.server();
            let path = target.host_path();
            self.inner.remember_claim(server, path, None, false);
            let mut target = self.inner
                .call_reply(
                    server,
                    Request::ChatResolveLink {
                        folder_path: path.to_owned(),
                        session_id: $session_id,
                        url: $url,
                    },
                )
                .await?
                .$method()?;
            // Resolution belongs to the session's daemon; desktop file
            // operations must retain that owner rather than open locally.
            if let axome_protocol::chat::ChatLinkTarget::File { path, .. } = &mut target {
                *path = Target::remote_uri(server, path);
            }
            Ok(target)
        }
    };
    (
        #[route(project_path)]
        FilePaste => $method:ident(
            $project_path:ident: $project_path_type:ty,
            $target_dir:ident: $target_dir_type:ty,
            $op:ident: $op_type:ty,
            $sources:ident: $sources_type:ty,
            $collision_policy:ident: $collision_policy_type:ty,
            $rename_map:ident: $rename_map_type:ty,
            $permanent:ident: $permanent_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        #[allow(clippy::too_many_arguments)]
        pub async fn $method(
            &self,
            $project_path: $project_path_type,
            $target_dir: $target_dir_type,
            $op: $op_type,
            $sources: $sources_type,
            $collision_policy: $collision_policy_type,
            $rename_map: $rename_map_type,
            $permanent: $permanent_type,
        ) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$project_path)?;
            let server = target.server();
            let path = target.host_path();
            self.inner.remember_claim(server, path, None, false);
            let sources = paste_sources(server, &$sources)?;
            let rename_map = match $rename_map {
                Some(map) => Some(
                    map.into_iter()
                        .map(|(source, name)| {
                            paste_source(server, &source).map(|source| (source, name))
                        })
                        .collect::<Result<HashMap<String, String>, ApiError>>()?,
                ),
                None => None,
            };
            let mut mappings = self.inner
                .call_reply(
                    server,
                    Request::FilePaste {
                        project_path: path.to_owned(),
                        target_dir: $target_dir,
                        op: $op,
                        sources,
                        collision_policy: $collision_policy,
                        rename_map,
                        permanent: $permanent,
                    },
                )
                .await?
                .$method()?;
            for mapping in &mut mappings {
                // Hand back the URI the caller pasted, not the daemon path.
                mapping.source = Target::remote_uri(server, &mapping.source);
            }
            Ok(mappings)
        }
    };
    (
        #[route(project_path)]
        FilePasteCollisions => $method:ident(
            $project_path:ident: $project_path_type:ty,
            $target_dir:ident: $target_dir_type:ty,
            $sources:ident: $sources_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $project_path: $project_path_type,
            $target_dir: $target_dir_type,
            $sources: $sources_type,
        ) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$project_path)?;
            let server = target.server();
            let path = target.host_path();
            self.inner.remember_claim(server, path, None, false);
            let sources = paste_sources(server, &$sources)?;
            let mut collisions = self.inner
                .call_reply(
                    server,
                    Request::FilePasteCollisions {
                        project_path: path.to_owned(),
                        target_dir: $target_dir,
                        sources,
                    },
                )
                .await?
                .$method()?;
            for collision in &mut collisions {
                collision.source = Target::remote_uri(server, &collision.source);
            }
            Ok(collisions)
        }
    };
    (
        #[route(opt_folder_path)]
        SettingsGetEffective => $method:ident(
            $folder_path:ident: $folder_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        /// Host sections resolve where the folder lives; desktop sections
        /// describe this window, so the local layer wins for those.
        pub async fn $method(&self, $folder_path: $folder_path_type) -> Result<$return_type, ApiError> {
            let target = $folder_path.as_deref().map(Target::parse).transpose()?;
            let server = target.as_ref().map_or(LOCAL, Target::server);
            let folder_path = target.as_ref().map(|target| target.host_path().to_owned());
            let mut settings = self.inner.call_reply(server, Request::SettingsGetEffective { folder_path }).await?.$method()?;
            if server != LOCAL {
                let local = self.inner.call_reply(LOCAL, Request::SettingsGetEffective { folder_path: None }).await?.$method()?;
                merge_desktop_sections(&mut settings, local, server);
            }
            Ok(settings)
        }
    };
    (
        #[route(folder_path)]
        SettingsOpenFolderFile => $method:ident(
            $folder_path:ident: $folder_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $folder_path: $folder_path_type) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$folder_path)?;
            let server = target.server();
            let path = target.host_path();
            self.inner.remember_claim(server, path, None, false);
            let mut result = self.inner.call_reply(server, Request::SettingsOpenFolderFile { folder_path: path.to_owned() }).await?.$method()?;
            result.path = Target::remote_uri(server, &result.path);
            Ok(result)
        }
    };
    (
        #[route(server)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        /// Host-global operations target the named paired service or the local service.
        pub async fn $method(
            &self,
            server: Option<String>,
            $($argument: $argument_type),*
        ) -> Result<$return_type, ApiError> {
            self.inner.call_reply(server.as_deref().unwrap_or(LOCAL), Request::$variant { $($argument),* }).await?.$method().map_err(ApiError::from)
        }
    };
    (
        #[route(opt_folder_path)]
        $variant:ident => $method:ident(
            $folder_path:ident: $folder_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $folder_path: $folder_path_type,
        ) -> Result<$return_type, ApiError> {
            let target = $folder_path.as_deref().map(Target::parse).transpose()?;
            let server = target.as_ref().map_or(LOCAL, Target::server);
            let folder_path = target.as_ref().map(|target| target.host_path().to_owned());
            if let Some(path) = folder_path.as_deref() {
                self.inner.remember_claim(server, path, None, false);
            }
            self.inner.call_reply(server, Request::$variant { folder_path }).await?.$method().map_err(ApiError::from)
        }
    };
    (
        #[route(folder_path)]
        LspStart => $method:ident(
            $session_id:ident: $session_id_type:ty,
            $folder_path:ident: $folder_path_type:ty,
            $server_definition_id:ident: $server_definition_id_type:ty,
            $root_path:ident: $root_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            owner_id: Option<String>,
            $session_id: $session_id_type,
            $folder_path: $folder_path_type,
            $server_definition_id: $server_definition_id_type,
            $root_path: $root_path_type,
            events: EventSink<axome_protocol::lsp::LspEvent>,
        ) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$folder_path)?;
            let server = target.server();
            let path = target.host_path();
            self.inner.remember_claim(server, path, None, false);
            // The language server only ever sees daemon-absolute paths.
            let root_path = daemon_root_path(server, &$root_path);
            // Register before starting: the daemon rejects a start whose
            // event stream is missing.
            self.inner
                .lsp
                .attach(&self.inner, &$session_id, server, owner_id, events)
                .await?;
            let result = self.inner
                .call_reply(
                    server,
                    Request::LspStart {
                        session_id: $session_id.clone(),
                        folder_path: path.to_owned(),
                        server_definition_id: $server_definition_id,
                        root_path,
                    },
                )
                .await
                .and_then(|reply| reply.$method().map_err(ApiError::from));
            if result.is_err() {
                self.inner.lsp.cancel(&$session_id);
            }
            result
        }
    };
    (
        #[route(lsp)]
        LspStop => $method:ident($session_id:ident: $session_id_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $session_id: $session_id_type) -> Result<$return_type, ApiError> {
            let Some(server) = self.inner.lsp.server_for(&$session_id) else { return Ok(Default::default()); };
            // The daemon stops this LSP server when its stream ends. A stop
            // for the same ID could then reach a replacement session.
            if self.inner.lsp.cancel_if_ended(&$session_id) {
                return Ok(Default::default());
            }
            let result = self.inner
                .call_reply(
                    &server,
                    Request::LspStop {
                        session_id: $session_id.clone(),
                    },
                )
                .await
                    .and_then(|reply| reply.$method().map_err(ApiError::from));
            // Closing the stream is the backstop kill, so drop it either way.
            self.inner.lsp.cancel(&$session_id);
            result
        }
    };
    (
        #[route(none)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $($argument: $argument_type),*
        ) -> Result<$return_type, ApiError> {
            self.inner.call_reply(LOCAL, Request::$variant { $($argument),* }).await?.$method().map_err(ApiError::from)
        }
    };
    (#[route(local)] $($row:tt)*) => {
        define_router_operation!(#[route(none)] $($row)*);
    };
    (#[route(folder_read)] $($row:tt)*) => {
        define_router_operation!(@unclaimed $($row)*);
    };
    (#[route(document)] $($row:tt)*) => {
        define_router_operation!(@unclaimed $($row)*);
    };
    (@unclaimed $variant:ident => $method:ident($path:ident: $path_type:ty $(, $argument:ident: $argument_type:ty)*) -> $return_type:ty;) => {
        define_router_operation!(@path $path, false,
            $variant => $method($path: $path_type $(, $argument: $argument_type)*) -> $return_type;);
    };
    (
        #[route($route:ident)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        define_router_operation!(@path $route, true,
            $variant => $method($($argument: $argument_type),*) -> $return_type;);
    };
    (
        @path $route:ident, $claim:literal,
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $($argument: $argument_type),*
        ) -> Result<$return_type, ApiError> {
            let target = Target::parse(&$route)?;
            let server = target.server();
            let path = target.host_path();
            if $claim {
                self.inner.remember_claim(server, path, None, false);
            }
            let $route = path.to_owned();
            self.inner
                .call_reply(server, Request::$variant { $($argument),* })
                .await?
                .$method()
                .map_err(ApiError::from)
        }
    };
}

macro_rules! define_router_operations {
    (
        $(
            #[route($route:ident)]
            $variant:ident => $method:ident(
                $($argument:ident: $argument_type:ty),* $(,)?
            ) -> $return_type:ty;
        )*
    ) => {
        impl WorkspaceRouter {
            $(
                define_router_operation! {
                    #[route($route)]
                    $variant => $method(
                        $($argument: $argument_type),*
                    ) -> $return_type;
                }
            )*
        }
    };
}

axome_protocol::axome_rpc_ops!(define_router_operations);

impl WorkspaceRouter {
    pub async fn shell_start(
        &self,
        run_id: String,
        folder_path: String,
        preset: Option<String>,
        cols: u16,
        rows: u16,
        subscriber: RunViewSubscriber,
    ) -> Result<u64, ApiError> {
        let terminal = run_terminal(
            &folder_path,
            PtyKind::Shell {
                preset: preset.clone(),
            },
        )?;
        let request = Request::ShellStart {
            run_id: run_id.clone(),
            folder_path: terminal.folder_path.clone(),
            preset,
            cols,
            rows,
        };
        self.start_run(
            run_id,
            terminal,
            request,
            Reply::shell_start,
            (cols, rows),
            subscriber,
        )
        .await
    }

    pub async fn tasks_start(
        &self,
        run_id: String,
        folder_path: String,
        task_id: String,
        active_file_path: Option<String>,
        cols: u16,
        rows: u16,
        subscriber: RunViewSubscriber,
    ) -> Result<u64, ApiError> {
        let terminal = run_terminal(
            &folder_path,
            PtyKind::Task {
                task_id: task_id.clone(),
            },
        )?;
        let request = Request::TasksStart {
            run_id: run_id.clone(),
            folder_path: terminal.folder_path.clone(),
            task_id,
            active_file_path,
            cols,
            rows,
        };
        self.start_run(
            run_id,
            terminal,
            request,
            Reply::tasks_start,
            (cols, rows),
            subscriber,
        )
        .await
    }

    pub async fn pty_attach_view(
        &self,
        run_id: String,
        folder_path: String,
        terminal: PtyKind,
        cols: u16,
        rows: u16,
        subscriber: RunViewSubscriber,
    ) -> Result<u64, ApiError> {
        let terminal = run_terminal(&folder_path, terminal)?;
        self.attach_run(run_id, terminal, (cols, rows), subscriber)
            .await
    }

    pub async fn pty_detach_view(
        &self,
        run_id: String,
        window: String,
        token: u64,
    ) -> Result<(), ApiError> {
        self.inner.runs.detach_view(&run_id, &window, token);
        Ok(())
    }

    pub async fn run_write(
        &self,
        run_id: String,
        window: String,
        token: u64,
        data: Vec<u8>,
    ) -> Result<(), ApiError> {
        self.inner
            .runs
            .input(&run_id, &window, token, Upstream::Bytes(data))
    }

    pub async fn run_resize(
        &self,
        run_id: String,
        window: String,
        token: u64,
        cols: u16,
        rows: u16,
    ) -> Result<(), ApiError> {
        self.inner.runs.input(
            &run_id,
            &window,
            token,
            Upstream::Control(PtyUp::Resize { cols, rows }),
        )
    }

    pub async fn list_completed_terminals(
        &self,
        folder_path: String,
    ) -> Result<Vec<CompletedTerminalItem>, ApiError> {
        let target = Target::parse(&folder_path)?;
        let server = target.server();
        let mut items = self
            .inner
            .call_reply(
                server,
                Request::ListCompletedTerminals {
                    folder_path: Target::normalize_remote_path(target.host_path())?,
                },
            )
            .await?
            .list_completed_terminals()
            .map_err(ApiError::from)?;
        for item in &mut items {
            item.folder_path = Target::remote_uri(server, &item.folder_path);
        }
        Ok(items)
    }

    /// An unreachable daemon fails the action; nothing is queued for later.
    pub async fn terminal_action(
        &self,
        folder_path: String,
        run_id: String,
        terminal: PtyKind,
        action: TerminalAction,
    ) -> Result<(), ApiError> {
        let target = Target::parse(&folder_path)?;
        let server = target.server();
        self.inner
            .call_reply(
                server,
                Request::TerminalAction {
                    folder_path: Target::normalize_remote_path(target.host_path())?,
                    run_id: run_id.clone(),
                    terminal: terminal.clone(),
                    action,
                },
            )
            .await?
            .terminal_action()
            .map_err(ApiError::from)?;
        if action == TerminalAction::Close {
            self.inner.runs.closed(&run_id, server, &terminal);
        }
        Ok(())
    }

    async fn start_run(
        &self,
        run_id: String,
        terminal: Terminal,
        request: Request,
        decode: impl FnOnce(Reply) -> Result<(), axome_protocol::rpc::WireError>,
        dimensions: (u16, u16),
        subscriber: RunViewSubscriber,
    ) -> Result<u64, ApiError> {
        self.inner.runs.validate_start(&run_id, &terminal)?;
        self.inner
            .remember_claim(&terminal.server, &terminal.folder_path, None, false);
        let reply = self.inner.call_reply(&terminal.server, request).await?;
        decode(reply).map_err(ApiError::from)?;
        self.attach_run(run_id, terminal, dimensions, subscriber)
            .await
    }

    async fn attach_run(
        &self,
        run_id: String,
        terminal: Terminal,
        dimensions: (u16, u16),
        subscriber: RunViewSubscriber,
    ) -> Result<u64, ApiError> {
        let window = subscriber.view.window.label().to_owned();
        let (token, ready) = self.inner.runs.attach(
            &self.inner,
            run_id.clone(),
            terminal,
            subscriber,
            dimensions,
        )?;
        match tokio::time::timeout(std::time::Duration::from_secs(15), ready).await {
            Ok(Ok(result)) => result.map(|()| token),
            Ok(Err(_)) => Err(ApiError::NotFound("Terminal view is closed".into())),
            Err(_) => {
                self.pty_detach_view(run_id, window, token).await?;
                Err(ApiError::Pty(
                    "Timed out waiting for daemon PTY replay".into(),
                ))
            }
        }
    }
}

fn run_terminal(folder_path: &str, kind: PtyKind) -> Result<Terminal, ApiError> {
    let target = Target::parse(folder_path)?;
    Ok(Terminal {
        server: target.server().to_owned(),
        folder_path: Target::normalize_remote_path(target.host_path())?,
        kind,
    })
}
