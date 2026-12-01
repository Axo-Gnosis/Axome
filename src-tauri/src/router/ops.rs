use super::{
    remote_runs::{RemoteTerminal, Upstream},
    remotes::merge_desktop_sections,
    target::{
        daemon_root_path, reject_remote_sources, remote_child_uri, remote_paste_source,
        remote_paste_sources, Target,
    },
    WorkspaceRouter,
};
use axome_core::{
    errors::ApiError,
    events::{EventSink, HostEvent},
    services::pty::{validate_dimensions, PtyViewSubscriber},
};
use axome_protocol::{
    pty::{CompletedTerminalItem, PtyKind, TerminalAction},
    rpc::{PtyUp, Reply, Request, RunStatus},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

macro_rules! define_router_operation {
    (#[route(none)] ActiveWorkList => $($row:tt)*) => {};
    (#[route(path)] GitWorktreeList => $($row:tt)*) => {};
    (#[route(path)] GitWorktreeDefaultPath => $($row:tt)*) => {};
    (#[route(path)] GitWorktree => $($row:tt)*) => {};
    (#[route(path)] GitListBranches => $($row:tt)*) => {};
    (
        #[route(path)]
        GitGetBrief => $method:ident($path:ident: $path_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $path: $path_type) -> Result<$return_type, ApiError> {
            if let Target::Remote { server, path } = Target::parse(&$path)? {
                // Project discovery reads repository status without claiming the folder.
                return self.call_reply(server, Request::GitGetBrief { path: path.to_owned() })
                    .await?.$method().map_err(ApiError::from);
            }
            self.local(move |host| host.$method($path)).await
        }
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
            subscriber_id: String,
            $project_path: $project_path_type,
            $dirs: $dirs_type,
        ) -> Result<$return_type, ApiError> {
            if let Target::Remote { server, path } = Target::parse(&$project_path)? {
                self.inner.remember_claim(server, path, Some($dirs.clone()), false);
                return self
                    .call_reply(
                        server,
                        Request::FilesWatchDirs {
                            project_path: path.to_owned(),
                            dirs: $dirs,
                        },
                    )
                    .await?
                    .$method()
                    .map_err(ApiError::from);
            }
            self.local(move |host| host.$method(subscriber_id, $project_path, $dirs)).await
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
            if let Target::Remote { server, path } = Target::parse(&$project_path)? {
                self.inner.remember_claim(server, path, None, true);
                return self
                    .call_reply(
                        server,
                        Request::GitWatch {
                            project_path: path.to_owned(),
                        },
                    )
                    .await?
                    .$method()
                    .map_err(ApiError::from);
            }
            self.local(move |host| host.$method($project_path, owned)).await
        }
    };
    (
        #[route(path)]
        FolderResolve => $method:ident($path:ident: $path_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $path: $path_type) -> Result<$return_type, ApiError> {
            if let Target::Remote {
                server,
                path: remote_path,
            } = Target::parse(&$path)?
            {
                let mut folder = self
                    .call_reply(
                        server,
                        Request::FolderResolve {
                            path: remote_path.to_owned(),
                        },
                    )
                    .await?
                    .$method()
                    .map_err(ApiError::from)?;
                folder.path = Target::remote_uri(server, &folder.path);
                return Ok(folder);
            }
            self.local(move |host| host.$method($path)).await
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
            if let Target::Remote {
                server,
                path: remote_path,
            } = Target::parse(&$path)?
            {
                // Browsing claims nothing; entries come back as remote URIs so
                // the switcher keeps navigating the same workspace.
                let mut entries = self
                    .call_reply(
                        server,
                        Request::FolderListEntries {
                            path: remote_path.to_owned(),
                            show_hidden: $show_hidden,
                        },
                    )
                    .await?
                    .$method()
                    .map_err(ApiError::from)?;
                for entry in &mut entries {
                    entry.path = Target::remote_uri(server, &entry.path);
                }
                return Ok(entries);
            }
            self.local(move |host| host.$method($path, $show_hidden)).await
        }
    };
    (
        #[route(path)]
        FolderPathRoot => $method:ident($path:ident: $path_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $path: $path_type) -> Result<$return_type, ApiError> {
            if let Target::Remote {
                server,
                path: remote_path,
            } = Target::parse(&$path)?
            {
                // Browsing claims nothing; the root names a place on that server.
                let mut root = self
                    .call_reply(
                        server,
                        Request::FolderPathRoot {
                            path: remote_path.to_owned(),
                        },
                    )
                    .await?
                    .$method()
                    .map_err(ApiError::from)?;
                root.path = Target::remote_uri(server, &root.path);
                return Ok(root);
            }
            self.local(move |host| host.$method($path)).await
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
            let Some(server) = self.inner.remote_runs.server_for(&$run_id) else {
                return self.local_run_status($run_id).await;
            };
            self.call_reply(&server, Request::RunStatus { run_id: $run_id })
                .await?
                .$method()
                .map_err(ApiError::from)
        }
    };
    (
        #[route(none)]
        AppRuntimeInfo => $method:ident() -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            name: String,
            version: String,
        ) -> Result<$return_type, ApiError> {
            self.local(move |host| host.$method(name, version)).await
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
            if let Target::Remote { server, path } = Target::parse(&$folder_path)? {
                self.inner.remember_claim(server, path, None, false);
                let mut target = self
                    .call_reply(
                        server,
                        Request::ChatResolveLink {
                            folder_path: path.to_owned(),
                            session_id: $session_id,
                            url: $url,
                        },
                    )
                    .await?
                    .$method()
                    .map_err(ApiError::from)?;
                // Resolution belongs to the session's daemon; desktop file
                // operations must retain that owner rather than open locally.
                if let axome_protocol::chat::ChatLinkTarget::File { path, .. } = &mut target {
                    *path = Target::remote_uri(server, path);
                }
                return Ok(target);
            }
            self.local(move |host| host.$method($folder_path, $session_id, $url)).await
        }
    };
    (
        #[route(project_path)]
        FileRename => $method:ident(
            $project_path:ident: $project_path_type:ty,
            $old_path:ident: $old_path_type:ty,
            $new_path:ident: $new_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $project_path: $project_path_type,
            $old_path: $old_path_type,
            $new_path: $new_path_type,
        ) -> Result<$return_type, ApiError> {
            if let Target::Remote { server, path } = Target::parse(&$project_path)? {
                self.inner.remember_claim(server, path, None, false);
                self.call_reply(
                    server,
                    Request::FileRename {
                        project_path: path.to_owned(),
                        old_path: $old_path.clone(),
                        new_path: $new_path.clone(),
                    },
                )
                .await?
                .$method()
                .map_err(ApiError::from)?;
                return self.emit(HostEvent::FileMoved {
                    folder_path: PathBuf::from(Target::remote_uri(server, path)),
                    old_path: remote_child_uri(server, path, &$old_path),
                    new_path: remote_child_uri(server, path, &$new_path),
                    replace_destination: false,
                });
            }
            self.local(move |host| host.$method($project_path, $old_path, $new_path)).await
        }
    };
    (
        #[route(project_path)]
        FileDelete => $method:ident(
            $project_path:ident: $project_path_type:ty,
            $file_path:ident: $file_path_type:ty,
            $permanent:ident: $permanent_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $project_path: $project_path_type,
            $file_path: $file_path_type,
            $permanent: $permanent_type,
        ) -> Result<$return_type, ApiError> {
            if let Target::Remote { server, path } = Target::parse(&$project_path)? {
                self.inner.remember_claim(server, path, None, false);
                self.call_reply(
                    server,
                    Request::FileDelete {
                        project_path: path.to_owned(),
                        file_path: $file_path.clone(),
                        permanent: $permanent,
                    },
                )
                .await?
                .$method()
                .map_err(ApiError::from)?;
                return self.emit(HostEvent::FileDeleted(remote_child_uri(
                    server,
                    path,
                    &$file_path,
                )));
            }
            self.local(move |host| host.$method($project_path, $file_path, $permanent)).await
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
            if let Target::Remote { server, path } = Target::parse(&$project_path)? {
                self.inner.remember_claim(server, path, None, false);
                let sources = remote_paste_sources(server, &$sources)?;
                let rename_map = match $rename_map {
                    Some(map) => Some(
                        map.into_iter()
                            .map(|(source, name)| {
                                remote_paste_source(server, &source).map(|source| (source, name))
                            })
                            .collect::<Result<HashMap<String, String>, ApiError>>()?,
                    ),
                    None => None,
                };
                let cut = $op == "cut";
                let mut mappings = self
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
                    .$method()
                    .map_err(ApiError::from)?;
                for mapping in &mut mappings {
                    if cut {
                        self.emit(HostEvent::FileMoved {
                            folder_path: PathBuf::from(Target::remote_uri(server, path)),
                            old_path: PathBuf::from(Target::remote_uri(server, &mapping.source)),
                            new_path: remote_child_uri(server, path, &mapping.destination),
                            replace_destination: true,
                        })?;
                    }
                    // Hand back the URI the caller pasted, not the daemon path.
                    mapping.source = Target::remote_uri(server, &mapping.source);
                }
                return Ok(mappings);
            }
            reject_remote_sources(&$sources)?;
            self.local(move |host| host.$method(
                    $project_path,
                    $target_dir,
                    $op,
                    $sources,
                    $collision_policy,
                    $rename_map,
                    $permanent,
                ))
                .await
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
            if let Target::Remote { server, path } = Target::parse(&$project_path)? {
                self.inner.remember_claim(server, path, None, false);
                let sources = remote_paste_sources(server, &$sources)?;
                let mut collisions = self
                    .call_reply(
                        server,
                        Request::FilePasteCollisions {
                            project_path: path.to_owned(),
                            target_dir: $target_dir,
                            sources,
                        },
                    )
                    .await?
                    .$method()
                    .map_err(ApiError::from)?;
                for collision in &mut collisions {
                    collision.source = Target::remote_uri(server, &collision.source);
                }
                return Ok(collisions);
            }
            reject_remote_sources(&$sources)?;
            self.local(move |host| host.$method($project_path, $target_dir, $sources)).await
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
            if let Some(folder_path) = $folder_path.as_deref() {
                if let Target::Remote { server, path } = Target::parse(folder_path)? {
                    let mut remote = self
                        .call_reply(
                            server,
                            Request::SettingsGetEffective {
                                folder_path: Some(path.to_owned()),
                            },
                        )
                        .await?
                        .$method()
                        .map_err(ApiError::from)?;
                    let local = self.local(move |host| host.$method(None)).await?;
                    merge_desktop_sections(&mut remote, local, server);
                    return Ok(remote);
                }
            }
            self.local(move |host| host.$method($folder_path)).await
        }
    };
    (
        #[route(folder_path)]
        SettingsOpenFolderFile => $method:ident(
            $folder_path:ident: $folder_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $folder_path: $folder_path_type) -> Result<$return_type, ApiError> {
            let routed = match Target::parse(&$folder_path)? {
                Target::Local => None,
                Target::Remote { server, path } => Some((server.to_owned(), path.to_owned())),
            };
            if let Some((server, path)) = routed {
                self.inner.remember_claim(&server, &path, None, false);
                let mut result = self
                    .call_reply(&server, Request::SettingsOpenFolderFile { folder_path: path })
                    .await?
                    .$method()
                    .map_err(ApiError::from)?;
                // The file the caller opens next lives on the daemon.
                result.path = Target::remote_uri(&server, &result.path);
                return Ok(result);
            }
            self.local(move |host| host.$method($folder_path)).await
        }
    };
    (
        #[route(server)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        /// Host-global operations target the named server, or the desktop host.
        pub async fn $method(
            &self,
            server: Option<String>,
            $($argument: $argument_type),*
        ) -> Result<$return_type, ApiError> {
            if let Some(server) = server.as_deref() {
                return self
                    .call_reply(server, Request::$variant { $($argument),* })
                    .await?
                    .$method()
                    .map_err(ApiError::from);
            }
            self.local(move |host| host.$method($($argument),*)).await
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
            if let Some(folder_path) = $folder_path.as_deref() {
                if let Target::Remote { server, path } = Target::parse(folder_path)? {
                    self.inner.remember_claim(server, path, None, false);
                    return self
                        .call_reply(
                            server,
                            Request::$variant {
                                $folder_path: Some(path.to_owned()),
                            },
                        )
                        .await?
                        .$method()
                        .map_err(ApiError::from);
                }
            }
            self.local(move |host| host.$method($folder_path)).await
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
            if let Target::Remote { server, path } = Target::parse(&$folder_path)? {
                self.inner.remember_claim(server, path, None, false);
                // The language server only ever sees daemon-absolute paths.
                let root_path = daemon_root_path(server, &$root_path);
                // Register before starting: the daemon rejects a start whose
                // event stream is missing.
                self.inner
                    .remote_lsp
                    .attach(&self.inner, &$session_id, server, owner_id, events)
                    .await?;
                let result = self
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
                    self.inner.remote_lsp.cancel(&$session_id);
                }
                return result;
            }
            self.local(move |host| host.$method(
                    owner_id,
                    $session_id,
                    $folder_path,
                    $server_definition_id,
                    $root_path,
                    events,
                ))
                .await
        }
    };
    (
        #[route(lsp)]
        LspStop => $method:ident($session_id:ident: $session_id_type:ty $(,)?) -> $return_type:ty;
    ) => {
        pub async fn $method(&self, $session_id: $session_id_type) -> Result<$return_type, ApiError> {
            let Some(server) = self.inner.remote_lsp.server_for(&$session_id) else {
                return self.local(move |host| host.$method($session_id)).await;
            };
            // The daemon stops this LSP server when its stream ends. A stop
            // for the same ID could then reach a replacement session.
            if self.inner.remote_lsp.cancel_if_ended(&$session_id) {
                return Ok(Default::default());
            }
            let result = self
                .call_reply(
                    &server,
                    Request::LspStop {
                        session_id: $session_id.clone(),
                    },
                )
                .await
                    .and_then(|reply| reply.$method().map_err(ApiError::from));
            // Closing the stream is the backstop kill, so drop it either way.
            self.inner.remote_lsp.cancel(&$session_id);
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
            self.local(move |host| host.$method($($argument),*)).await
        }
    };
    (
        #[route(folder_read)]
        $variant:ident => $method:ident($folder_path:ident: $folder_path_type:ty $(,)?) -> $return_type:ty;
    ) => {
        define_router_operation!(@path $folder_path, false, [$folder_path],
            $variant => $method($folder_path: $folder_path_type) -> $return_type;);
    };
    (
        #[route(folder_host)]
        $variant:ident => $method:ident(
            $folder_path:ident: $folder_path_type:ty,
            $($argument:ident: $argument_type:ty),+ $(,)?
        ) -> $return_type:ty;
    ) => {
        define_router_operation!(@path $folder_path, false, [$($argument),+],
            $variant => $method($folder_path: $folder_path_type, $($argument: $argument_type),+) -> $return_type;);
    };
    (
        #[route(document)]
        $variant:ident => $method:ident(
            $project_path:ident: $project_type:ty,
            $($argument:ident: $argument_type:ty),+ $(,)?
        ) -> $return_type:ty;
    ) => {
        define_router_operation!(@path $project_path, false, [$project_path, $($argument),+],
            $variant => $method($project_path: $project_type, $($argument: $argument_type),+) -> $return_type;);
    };
    (
        #[route($route:ident)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        define_router_operation!(@path $route, true, [$($argument),*],
            $variant => $method($($argument: $argument_type),*) -> $return_type;);
    };
    (
        @path $route:ident, $claim:literal, [$($host_arg:ident),*],
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        pub async fn $method(
            &self,
            $($argument: $argument_type),*
        ) -> Result<$return_type, ApiError> {
            if let Target::Remote { server, path } = Target::parse(&$route)? {
                if $claim {
                    self.inner.remember_claim(server, path, None, false);
                }
                let $route = path.to_owned();
                return self
                    .call_reply(server, Request::$variant { $($argument),* })
                    .await?
                    .$method()
                    .map_err(ApiError::from);
            }
            self.local(move |host| host.$method($($host_arg),*)).await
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
        subscriber: PtyViewSubscriber,
    ) -> Result<u64, ApiError> {
        if let Target::Remote { server, path } = Target::parse(&folder_path)? {
            let terminal = remote_terminal(
                server,
                path,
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
            return self
                .start_remote_run(
                    run_id,
                    terminal,
                    request,
                    Reply::shell_start,
                    (cols, rows),
                    subscriber,
                )
                .await;
        }
        self.local(move |host| {
            attachment(host.shell_start(
                run_id,
                folder_path,
                preset,
                cols,
                rows,
                Some(subscriber),
            )?)
        })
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
        subscriber: PtyViewSubscriber,
    ) -> Result<u64, ApiError> {
        if let Target::Remote { server, path } = Target::parse(&folder_path)? {
            let terminal = remote_terminal(
                server,
                path,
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
            return self
                .start_remote_run(
                    run_id,
                    terminal,
                    request,
                    Reply::tasks_start,
                    (cols, rows),
                    subscriber,
                )
                .await;
        }
        self.local(move |host| {
            attachment(host.tasks_start(
                run_id,
                folder_path,
                task_id,
                active_file_path,
                cols,
                rows,
                Some(subscriber),
            )?)
        })
        .await
    }

    pub async fn pty_attach_view(
        &self,
        run_id: String,
        folder_path: String,
        terminal: PtyKind,
        cols: u16,
        rows: u16,
        subscriber: PtyViewSubscriber,
    ) -> Result<u64, ApiError> {
        validate_dimensions(cols, rows).map_err(ApiError::InvalidArgument)?;
        if let Target::Remote { server, path } = Target::parse(&folder_path)? {
            let terminal = remote_terminal(server, path, terminal)?;
            return self
                .attach_remote_run(run_id, terminal, (cols, rows), subscriber)
                .await;
        }
        self.local(move |host| {
            host.pty_attach_view(&run_id, &folder_path, terminal, cols, rows, subscriber)
        })
        .await
    }

    pub async fn pty_detach_view(
        &self,
        run_id: String,
        window: String,
        token: u64,
    ) -> Result<(), ApiError> {
        let inner = Arc::clone(&self.inner);
        self.local(move |host| {
            if !inner.remote_runs.detach_view(host, &run_id, &window, token) {
                // An expired remote token is still an idempotent detach, not a local request.
                let _ = host.pty.detach_view(&run_id, &window, token);
            }
            Ok(())
        })
        .await
    }

    pub async fn run_write(
        &self,
        run_id: String,
        window: String,
        token: u64,
        data: Vec<u8>,
    ) -> Result<(), ApiError> {
        self.input(&run_id, &window, token, Upstream::Bytes(data))
            .await
    }

    pub async fn run_resize(
        &self,
        run_id: String,
        window: String,
        token: u64,
        cols: u16,
        rows: u16,
    ) -> Result<(), ApiError> {
        validate_dimensions(cols, rows).map_err(ApiError::InvalidArgument)?;
        self.input(
            &run_id,
            &window,
            token,
            Upstream::Control(PtyUp::Resize { cols, rows }),
        )
        .await
    }

    async fn input(
        &self,
        id: &str,
        label: &str,
        token: u64,
        input: Upstream,
    ) -> Result<(), ApiError> {
        let inner = Arc::clone(&self.inner);
        let (id, label) = (id.to_owned(), label.to_owned());
        self.local(move |host| {
            if inner.remote_runs.server_for(&id).is_some() {
                return inner
                    .remote_runs
                    .input(&id, &label, token, input)
                    .unwrap_or_else(|| {
                        Err(ApiError::Pty("No active remote PTY attachment".into()))
                    });
            }
            let backend = host
                .pty
                .attachment_backend(&id, token, Some(&label))
                .map_err(ApiError::Pty)?;
            match input {
                Upstream::Bytes(data) => backend.write(&data),
                Upstream::Control(PtyUp::Resize { cols, rows }) => backend.resize(cols, rows),
            }
            .map_err(ApiError::Pty)
        })
        .await
    }

    pub async fn list_completed_terminals(
        &self,
        folder_path: String,
    ) -> Result<Vec<CompletedTerminalItem>, ApiError> {
        if let Target::Remote { server, path } = Target::parse(&folder_path)? {
            let mut items = self
                .call_reply(
                    server,
                    Request::ListCompletedTerminals {
                        folder_path: Target::normalize_remote_path(path)?,
                    },
                )
                .await?
                .list_completed_terminals()
                .map_err(ApiError::from)?;
            for item in &mut items {
                item.folder_path = Target::remote_uri(server, &item.folder_path);
            }
            return Ok(items);
        }
        self.local(move |host| host.list_completed_terminals(folder_path))
            .await
    }

    /// An unreachable daemon fails the action; nothing is queued for later.
    pub async fn terminal_action(
        &self,
        folder_path: String,
        run_id: String,
        terminal: PtyKind,
        action: TerminalAction,
    ) -> Result<(), ApiError> {
        if let Target::Remote { server, path } = Target::parse(&folder_path)? {
            self.call_reply(
                server,
                Request::TerminalAction {
                    folder_path: Target::normalize_remote_path(path)?,
                    run_id: run_id.clone(),
                    terminal: terminal.clone(),
                    action,
                },
            )
            .await?
            .terminal_action()
            .map_err(ApiError::from)?;
            if action == TerminalAction::Close {
                self.inner
                    .remote_runs
                    .closed(&self.inner.host, &run_id, server, &terminal);
            }
            return Ok(());
        }
        self.local(move |host| host.terminal_action(folder_path, run_id, terminal, action))
            .await
    }

    async fn local_run_status(&self, run_id: String) -> Result<RunStatus, ApiError> {
        self.local(move |host| host.run_status(&run_id)).await
    }

    async fn start_remote_run(
        &self,
        run_id: String,
        terminal: RemoteTerminal,
        request: Request,
        decode: impl FnOnce(Reply) -> Result<(), axome_protocol::rpc::WireError>,
        dimensions: (u16, u16),
        subscriber: PtyViewSubscriber,
    ) -> Result<u64, ApiError> {
        self.inner
            .remote_runs
            .validate_start(&self.inner.host, &run_id, &terminal)?;
        self.inner
            .remember_claim(&terminal.server, &terminal.folder_path, None, false);
        let reply = self.inner.call_reply(&terminal.server, request).await?;
        decode(reply).map_err(ApiError::from)?;
        self.attach_remote_run(run_id, terminal, dimensions, subscriber)
            .await
    }

    async fn attach_remote_run(
        &self,
        run_id: String,
        terminal: RemoteTerminal,
        dimensions: (u16, u16),
        subscriber: PtyViewSubscriber,
    ) -> Result<u64, ApiError> {
        let window = subscriber.view.window.label().to_owned();
        let (token, ready) = {
            let _admission = self.inner.host.admission.read().await;
            self.inner.remote_runs.adopt(
                &self.inner,
                run_id.clone(),
                terminal,
                subscriber,
                dimensions,
            )?
        };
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

fn attachment(token: Option<u64>) -> Result<u64, ApiError> {
    token.ok_or_else(|| ApiError::NotFound("Terminal view is closed".into()))
}

fn remote_terminal(server: &str, path: &str, kind: PtyKind) -> Result<RemoteTerminal, ApiError> {
    Ok(RemoteTerminal {
        server: server.to_owned(),
        folder_path: Target::normalize_remote_path(path)?,
        kind,
    })
}
