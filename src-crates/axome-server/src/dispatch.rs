use crate::{
    auth, config,
    context::{on_host, ServerContext},
    coordinator,
    folders::{require_absolute, FolderOperation},
    machines, membership, pairing,
    session::{unauthorized, Session},
    share,
};
use axome_client::{parse_id, MachineId};
use axome_core::{errors::ApiError, Host};
use axome_protocol::{
    git::{GitWorktreeCheckout, GitWorktreeList, GitWorktreeOp, GitWorktreeResult},
    machines::{Machine, Member, MemberSync, Membership, PairedDevice},
    pty::{PtyKind, TerminalAction},
    rpc::{Reply, Request, Response, RunStatus, WireError, MAX_WHOLE_FILE_BYTES},
    server_config::{RelayConfig, RelayProbe, ServerConfigView},
    share::ShareHost,
};
use std::sync::Arc;
use tokio::sync::Mutex;

struct DispatchRuntime<'a> {
    host: &'a Arc<Host>,
    context: &'a Arc<ServerContext>,
    session: &'a Arc<Mutex<Session>>,
}

/// One daemon-side method per operation, generated from its route key (see
/// `axome_rpc_ops!`). `manual` rows are written by hand below: explicit
/// ownership, streams, runs, machines, configuration and pairing.
macro_rules! dispatch_operation {
    (#[route(manual)] $($row:tt)*) => {};
    (
        #[route(host)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $($argument: $argument_type),*) -> Result<$return_type, WireError> {
            self.on_host(move |host| host.$method($($argument),*)).await
        }
    };
    (
        #[route(unclaimed)]
        $variant:ident => $method:ident(
            $path:ident: $path_type:ty $(, $argument:ident: $argument_type:ty)* $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $path: $path_type $(, $argument: $argument_type)*) -> Result<$return_type, WireError> {
            require_absolute(&$path, stringify!($path))?;
            self.on_host(move |host| host.$method($path $(, $argument)*)).await
        }
    };
    (
        #[route(document)]
        $variant:ident => $method:ident(
            $folder_path:ident: $folder_type:ty, $file_path:ident: $file_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $folder_path: $folder_type, $file_path: $file_type) -> Result<$return_type, WireError> {
            self.document_io($folder_path, move |host, root| host.$method(root, $file_path)).await
        }
    };
    (
        #[route(opt_folder_path)]
        $variant:ident => $method:ident(
            $folder_path:ident: $folder_path_type:ty $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $folder_path: $folder_path_type) -> Result<$return_type, WireError> {
            let folder = match $folder_path.as_deref() {
                Some(folder) => Some(self.claim(folder, "folder_path").await?),
                None => None,
            };
            match folder {
                Some(folder) => self.on_host_admitted(folder, move |host| host.$method($folder_path)).await,
                None => self.on_host(move |host| host.$method($folder_path)).await,
            }
        }
    };
    (
        #[route($route:ident)]
        $variant:ident => $method:ident(
            $($argument:ident: $argument_type:ty),* $(,)?
        ) -> $return_type:ty;
    ) => {
        async fn $method(&self, $($argument: $argument_type),*) -> Result<$return_type, WireError> {
            claim_key!($route);
            let folder = self.claim(&$route, stringify!($route)).await?;
            self.on_host_admitted(folder, move |host| host.$method($($argument),*)).await
        }
    };
}

/// The claim keys: the row claims the folder its argument of that name names.
/// Any other key is a table error.
macro_rules! claim_key {
    (folder_path) => {};
    (path) => {};
    ($other:ident) => {
        compile_error!(concat!("unsupported route key `", stringify!($other), "`"))
    };
}

/// Who may call a row: any paired client unless the table says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Authority {
    /// Only clients on this computer.
    Local,
    Paired,
    /// Also a machine that has not paired yet.
    Unpaired,
    /// Only a registered `axome-share` host syncing coordinator policy.
    ShareHost,
}

macro_rules! row_authority {
    () => {
        Authority::Paired
    };
    (local) => {
        Authority::Local
    };
    (unpaired) => {
        Authority::Unpaired
    };
    (share_host) => {
        Authority::ShareHost
    };
}

macro_rules! define_dispatch {
    (
        $(
            #[route($route:ident)] $(#[authority($authority:ident)])?
            $variant:ident => $method:ident(
                $($argument:ident: $argument_type:ty),* $(,)?
            ) -> $return_type:ty;
        )*
    ) => {
        fn authority(request: &Request) -> Authority {
            match request {
                $(Request::$variant { .. } => row_authority!($($authority)?),)*
            }
        }

        impl DispatchRuntime<'_> {
            async fn dispatch(&self, request: Request) -> Response {
                match request {
                    $(
                        Request::$variant { $($argument),* } => self
                            .$method($($argument),*)
                            .await
                            .map(Reply::$variant),
                    )*
                }
            }

            $(
                dispatch_operation! {
                    #[route($route)]
                    $variant => $method(
                        $($argument: $argument_type),*
                    ) -> $return_type;
                }
            )*
        }
    };
}

axome_protocol::axome_rpc_ops!(define_dispatch);

pub(crate) async fn handle(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    session: &Arc<Mutex<Session>>,
    request: Request,
) -> Response {
    let authority = authority(&request);
    {
        let session = session.lock().await;
        if session.is_share_host() && authority != Authority::ShareHost {
            return Err(unauthorized(
                "share host is not permitted to perform this action",
            ));
        }
        match authority {
            Authority::ShareHost => {
                if !session.is_share_host() {
                    return Err(unauthorized("only available to paired share hosts"));
                }
            }
            Authority::Unpaired => {}
            Authority::Paired => {
                session.require_paired()?;
            }
            Authority::Local => {
                session.require_paired()?;
                if !session.is_local() {
                    return Err(unauthorized("only available to clients on this computer"));
                }
            }
        }
    }
    DispatchRuntime {
        host,
        context,
        session,
    }
    .dispatch(request)
    .await
}

impl DispatchRuntime<'_> {
    async fn machines_list(&self) -> Result<Vec<Machine>, WireError> {
        Ok(machines::list(self.context))
    }

    async fn machine_pair(
        &self,
        link: String,
        name: String,
        replace: bool,
    ) -> Result<Machine, WireError> {
        machines::pair(self.host, self.context, link, name, replace).await
    }

    async fn machine_rename(&self, id: String, name: String) -> Result<(), WireError> {
        machines::rename(self.host, self.context, id, name).await
    }

    async fn machine_remove(&self, id: String) -> Result<(), WireError> {
        machines::remove(self.host, self.context, id).await
    }

    async fn membership_get(&self) -> Result<Option<Membership>, WireError> {
        machines::membership(self.host, self.context).await
    }

    async fn membership_leave(&self) -> Result<(), WireError> {
        Ok(membership::leave(self.context).await?)
    }

    async fn members_list(&self) -> Result<Vec<Member>, WireError> {
        let context = Arc::clone(self.context);
        self.on_host(move |host| {
            Ok(coordinator::effective_list(
                &host.dirs.data,
                &context.config.declared_members,
            )?)
        })
        .await
    }

    async fn member_remove(&self, id: String) -> Result<(), WireError> {
        let key = parse_id(&id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        pairing::revoke(self.host, self.context, key, true).await
    }

    async fn share_publishers_sync(&self) -> Result<Vec<String>, WireError> {
        let key = self
            .session
            .lock()
            .await
            .share_host_id()
            .ok_or_else(|| unauthorized("not a share host"))?;
        coordinator::share_publishers(self.context, key).await
    }

    async fn share_host_pair(
        &self,
        link: String,
        name: String,
        share_with_fleet: bool,
    ) -> Result<ShareHost, WireError> {
        share::pair_share_host(self.context, link, name, share_with_fleet).await
    }

    async fn share_host_remove(&self, id: String) -> Result<(), WireError> {
        share::remove_share_host(self.context, id).await
    }

    async fn share_host_set_default(&self, id: String) -> Result<(), WireError> {
        share::set_default_share_host(self.context, id).await
    }

    async fn share_artifact_download(
        &self,
        host_id: String,
        id: String,
        destination: String,
    ) -> Result<String, WireError> {
        require_absolute(&destination, "destination")?;
        self.on_host(move |host| host.share_artifact_download(host_id, id, destination))
            .await
    }

    async fn machines_leave(&self) -> Result<(), WireError> {
        let key = self.member_peer().await?;
        pairing::leave(self.host, self.context, key).await
    }

    async fn member_peer(&self) -> Result<MachineId, WireError> {
        self.session
            .lock()
            .await
            .machine_id()
            .ok_or_else(|| unauthorized("not a member"))
    }

    /// Open to unpaired machines: a removed member has lost its grant and must
    /// still hear `NotMember`. The roster, not the pairing, is the authority.
    async fn machines_sync(&self, addresses: Option<Vec<String>>) -> Result<MemberSync, WireError> {
        let key = self.member_peer().await?;
        coordinator::sync(self.context, key, addresses).await
    }

    async fn devices_list(&self) -> Result<Vec<PairedDevice>, WireError> {
        let context = Arc::clone(self.context);
        self.on_host(move |_| Ok(auth::list_devices(&context)?))
            .await
    }

    async fn device_remove(&self, id: String) -> Result<(), WireError> {
        let key = parse_id(&id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        pairing::revoke(self.host, self.context, key, false).await
    }

    async fn service_quit(&self) -> Result<(), WireError> {
        self.context.request_quit();
        Ok(())
    }

    async fn server_config_get(&self) -> Result<ServerConfigView, WireError> {
        config::get(self.context).await
    }

    async fn server_config_set_network(
        &self,
        enabled: bool,
    ) -> Result<ServerConfigView, WireError> {
        config::set_network(self.host, self.context, enabled).await
    }

    async fn server_config_set_coordinator(
        &self,
        enabled: bool,
    ) -> Result<ServerConfigView, WireError> {
        config::set_coordinator(self.host, self.context, enabled).await
    }

    async fn server_config_set_relay(
        &self,
        relay: RelayConfig,
    ) -> Result<ServerConfigView, WireError> {
        config::set_relay(self.host, self.context, relay).await
    }

    async fn server_config_remove_relay(&self, url: String) -> Result<ServerConfigView, WireError> {
        config::remove_relay(self.host, self.context, url).await
    }

    async fn server_config_probe_relay(&self, url: String) -> Result<RelayProbe, WireError> {
        config::probe_relay(url).await
    }

    async fn pairing_create(&self, host: Option<String>, join: bool) -> Result<String, WireError> {
        pairing::create(self.host, self.context, host, join).await
    }

    async fn chat_move(
        &self,
        source_host: Option<String>,
        folder_path: String,
        session_id: String,
        target_host: Option<String>,
        target_folder: String,
    ) -> Result<axome_protocol::session::ChatMoved, WireError> {
        crate::chat_transfer::move_chat(
            self.context,
            self.host,
            self.session,
            source_host,
            folder_path,
            session_id,
            target_host,
            target_folder,
        )
        .await
    }

    async fn on_host<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Arc<Host>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, WireError> {
        on_host(self.host, op).await
    }

    async fn on_host_admitted<T: Send + 'static>(
        &self,
        folder: FolderOperation,
        op: impl FnOnce(&Arc<Host>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, WireError> {
        let host = Arc::clone(self.host);
        Ok(tokio::task::spawn_blocking(move || {
            let _folder = folder;
            op(&host)
        })
        .await
        .map_err(ApiError::from)??)
    }

    async fn claim(&self, path: &str, field: &str) -> Result<FolderOperation, WireError> {
        self.context
            .folders
            .claim(self.host, self.session, path, field)
            .await
    }

    async fn folder_claim(&self, folder_path: String) -> Result<(), WireError> {
        self.claim(&folder_path, "folder_path").await.map(drop)
    }

    async fn folder_release(&self, folder_path: String) -> Result<(), WireError> {
        self.context
            .folders
            .release(self.host, self.session, &folder_path)
            .await
    }

    async fn app_runtime_info(&self) -> Result<axome_protocol::app::AppRuntimeInfo, WireError> {
        self.on_host(move |host| {
            host.app_runtime_info(
                env!("CARGO_PKG_NAME").into(),
                env!("CARGO_PKG_VERSION").into(),
            )
        })
        .await
    }

    /// Document I/O needs admission against destructive worktree changes, not a
    /// settings watcher or lasting folder ownership on this connection.
    async fn document_io<T: Send + 'static>(
        &self,
        folder_path: String,
        op: impl FnOnce(&Host, String) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, WireError> {
        require_absolute(&folder_path, "folder_path")?;
        self.on_host(move |host| {
            axome_core::services::folders::resolve_folder(&folder_path)?;
            op(host, folder_path)
        })
        .await
    }

    /// Writes mirror the read ceiling: a file too large to read back is not
    /// one the daemon will store either.
    async fn file_write(
        &self,
        folder_path: String,
        file_path: String,
        content: String,
        expected_version: Option<String>,
    ) -> Result<String, WireError> {
        if content.len() > MAX_WHOLE_FILE_BYTES {
            return Err(WireError::InvalidArgument {
                message: format!(
                    "File {file_path} exceeds the {MAX_WHOLE_FILE_BYTES}-byte write limit"
                ),
            });
        }
        self.document_io(folder_path, move |host, root| {
            host.file_write(root, file_path, content, expected_version)
        })
        .await
    }

    async fn files_watch_dirs(
        &self,
        folder_path: String,
        dirs: Vec<String>,
    ) -> Result<(), WireError> {
        let folder = self.claim(&folder_path, "folder_path").await?;
        let subscriber = self.session.lock().await.subscriber_id.clone();
        self.on_host_admitted(folder, move |host| {
            host.files_watch_dirs(subscriber, folder_path, dirs)
        })
        .await
    }

    async fn git_watch(&self, folder_path: String) -> Result<(), WireError> {
        let folder = self.claim(&folder_path, "folder_path").await?;
        // The shared folder guard fences publication against release.
        self.on_host_admitted(folder, move |host| host.git_watch(folder_path, |_| true))
            .await
    }

    async fn git_worktree_list(&self, path: String) -> Result<GitWorktreeList, WireError> {
        require_absolute(&path, "path")?;
        self.on_host(move |host| host.git_worktree_list(&path))
            .await
    }

    async fn git_worktree_default_path(
        &self,
        path: String,
        checkout: GitWorktreeCheckout,
        root: Option<String>,
    ) -> Result<String, WireError> {
        require_absolute(&path, "path")?;
        if let Some(root) = root.as_deref() {
            require_absolute(root, "root")?;
        }
        self.on_host(move |host| host.git_worktree_default_path(&path, checkout, root))
            .await
    }

    async fn git_worktree(
        &self,
        path: String,
        op: GitWorktreeOp,
    ) -> Result<GitWorktreeResult, WireError> {
        require_absolute(&path, "path")?;
        if !matches!(
            &op,
            GitWorktreeOp::Remove { .. } | GitWorktreeOp::Migrate { .. }
        ) {
            let folder = self.claim(&path, "path").await?;
            return self
                .on_host_admitted(folder, move |host| host.git_worktree(&path, op))
                .await;
        }
        // Authorization/controller admission already happened at the transport.
        // Never reclaim a folder the caller just released, or enter a shared
        // helper while holding the fair lock's exclusive permit.
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let admission = Arc::clone(&host.admission).write_owned().await;
            tokio::task::spawn_blocking(move || {
                let _admission = admission;
                let roots = host.git_worktree_affected_roots(&path, &op)?;
                context.folders.require_unowned_roots(&roots)?;
                let (removed, outcome) = host.drain_worktree_roots(&roots);
                for run_id in removed {
                    context.runs.invalidate(&run_id);
                }
                outcome?;
                host.git_worktree(&path, op).map_err(WireError::from)
            })
            .await
            .map_err(ApiError::from)?
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn start_run(
        &self,
        run_id: String,
        folder_path: String,
        start: impl FnOnce(&Host, String, String) -> Result<(), ApiError> + Send + 'static,
    ) -> Result<(), WireError> {
        let folder = self.claim(&folder_path, "folder_path").await?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        // Keep Host start and fanout publication together if the reply is canceled.
        tokio::spawn(async move {
            let _folder = folder;
            let _operation = context.runs.operation(&run_id).await;
            let id = run_id.clone();
            let server = Arc::clone(&context);
            tokio::task::spawn_blocking(move || {
                start(&host, id.clone(), folder_path)?;
                server.runs.publish_if_retained(&host, &id);
                Ok(())
            })
            .await
            .map_err(ApiError::from)?
        })
        .await
        .map_err(ApiError::from)?
    }

    /// Close retires the run's stream fanout; Stop leaves attached streams to see the exit.
    async fn terminal_action(
        &self,
        folder_path: String,
        run_id: String,
        terminal: PtyKind,
        action: TerminalAction,
    ) -> Result<(), WireError> {
        require_absolute(&folder_path, "folder_path")?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        // Finish the mutation and any fanout invalidation even if the reply is canceled.
        tokio::spawn(async move {
            let _admission = Arc::clone(&host.admission).read_owned().await;
            let _operation = context.runs.operation(&run_id).await;
            let id = run_id.clone();
            let server = Arc::clone(&context);
            tokio::task::spawn_blocking(move || {
                host.terminal_action(folder_path, id.clone(), terminal, action)?;
                if action == TerminalAction::Close {
                    server.runs.invalidate(&id);
                }
                Ok(())
            })
            .await
            .map_err(ApiError::from)?
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn shell_start(
        &self,
        run_id: String,
        folder_path: String,
        preset: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<(), WireError> {
        self.start_run(run_id, folder_path, move |host, id, folder| {
            host.shell_start(id, folder, preset, cols, rows)
        })
        .await
    }

    async fn tasks_start(
        &self,
        run_id: String,
        folder_path: String,
        task_id: String,
        active_file_path: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<(), WireError> {
        self.start_run(run_id, folder_path, move |host, id, folder| {
            host.tasks_start(id, folder, task_id, active_file_path, cols, rows)
        })
        .await
    }

    async fn run_status(&self, run_id: String) -> Result<RunStatus, WireError> {
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let _admission = Arc::clone(&host.admission).read_owned().await;
            let _operation = context.runs.operation(&run_id).await;
            tokio::task::spawn_blocking(move || host.run_status(&run_id))
                .await
                .map_err(ApiError::from)?
                .map_err(WireError::from)
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn lsp_start(
        &self,
        session_id: String,
        folder_path: String,
        server_definition_id: String,
        root_path: String,
    ) -> Result<(), WireError> {
        let folder = self.claim(&folder_path, "folder_path").await?;
        require_absolute(&root_path, "root_path")?;
        // The session's stream owns the server's lifetime, so a start without
        // one would spawn a process nobody can reach or kill, and only the
        // connection holding that stream may start it.
        let owner = self.session.lock().await.subscriber_id.clone();
        let lease = self.context.lsp.sink(&session_id, &owner).ok_or_else(|| {
            WireError::InvalidArgument {
                message: format!("no LSP stream is open for session {session_id}"),
            }
        })?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let _folder = folder;
            let _operation = Arc::clone(&lease.gate).lock_owned().await;
            if !context.lsp.is_current(&session_id, lease.token) {
                return Err(WireError::InvalidArgument {
                    message: "LSP stream closed before its server started".to_owned(),
                });
            }
            let id = session_id.clone();
            let start_host = Arc::clone(&host);
            tokio::task::spawn_blocking(move || {
                start_host.lsp_start(
                    id,
                    folder_path,
                    server_definition_id,
                    root_path,
                    lease.events,
                )
            })
            .await
            .map_err(ApiError::from)??;
            // Admission covers publication and this orphan cleanup even when
            // the RPC response was canceled while the child was spawning.
            if !context.lsp.is_current(&session_id, lease.token) {
                tokio::task::spawn_blocking(move || host.lsp_stop(session_id))
                    .await
                    .map_err(ApiError::from)??;
                return Err(WireError::InvalidArgument {
                    message: "LSP stream closed before its server started".to_owned(),
                });
            }
            Ok(())
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn lsp_stop(&self, session_id: String) -> Result<(), WireError> {
        // The connection holding the session's stream lease is the only one
        // allowed to stop it; otherwise one desktop could kill another's server.
        let owner = self.session.lock().await.subscriber_id.clone();
        let lease = self.context.lsp.sink(&session_id, &owner).ok_or_else(|| {
            WireError::InvalidArgument {
                message: format!("no LSP stream is open for session {session_id}"),
            }
        })?;
        let host = Arc::clone(self.host);
        let context = Arc::clone(self.context);
        tokio::spawn(async move {
            let _admission = Arc::clone(&host.admission).read_owned().await;
            let _operation = Arc::clone(&lease.gate).lock_owned().await;
            if !context.lsp.is_current(&session_id, lease.token) {
                return Err(WireError::InvalidArgument {
                    message: format!("no LSP stream is open for session {session_id}"),
                });
            }
            tokio::task::spawn_blocking(move || host.lsp_stop(session_id))
                .await
                .map_err(ApiError::from)??;
            Ok(())
        })
        .await
        .map_err(ApiError::from)?
    }

    async fn pair(&self, token: String, name: String, join: bool) -> Result<(), WireError> {
        pairing::accept(self.context, self.session, token, name, join).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        session::{cleanup_session, paired_session},
        test_future::pending,
        test_support::isolated,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Command,
        time::Duration,
    };

    struct WorktreeFixture {
        scratch: tempfile::TempDir,
        host: Arc<Host>,
        context: Arc<ServerContext>,
        main: String,
        linked: String,
    }

    impl WorktreeFixture {
        fn new() -> Self {
            let scratch = tempfile::tempdir().unwrap();
            let main = scratch.path().join("main");
            let linked = scratch.path().join("linked");
            fs::create_dir(&main).unwrap();
            let git = |args: &[&str]| {
                let output = Command::new("git")
                    .current_dir(&main)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            };
            git(&["init", "-q"]);
            fs::write(main.join("tracked"), "initial\n").unwrap();
            git(&["add", "tracked"]);
            git(&[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-qm",
                "initial",
            ]);
            git(&[
                "worktree",
                "add",
                "-q",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD",
            ]);
            let host = Arc::new(
                Host::new(
                    axome_core::HostOptions::new(
                        axome_core::HostDirs::under(scratch.path()),
                        "test.db",
                    ),
                    Arc::new(|_| Ok(())),
                )
                .unwrap(),
            );
            let (events, _) = tokio::sync::broadcast::channel(4);
            let context = Arc::new(ServerContext::for_test(&host, events));
            Self {
                scratch,
                host,
                context,
                main: main.to_str().unwrap().into(),
                linked: linked.to_str().unwrap().into(),
            }
        }

        fn runtime<'a>(&'a self, session: &'a Arc<Mutex<Session>>) -> DispatchRuntime<'a> {
            DispatchRuntime {
                host: &self.host,
                context: &self.context,
                session,
            }
        }
    }

    impl Drop for WorktreeFixture {
        fn drop(&mut self) {
            self.host.shutdown();
        }
    }

    #[test]
    fn only_explicit_claims_block_removal_after_passive_discovery() {
        if isolated("dispatch::tests::only_explicit_claims_block_removal_after_passive_discovery")
            .is_none()
        {
            return;
        }
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let fixture = WorktreeFixture::new();
                let observer = Arc::new(paired_session("passive-discovery"));
                let caller = Arc::new(paired_session("mutation"));
                let writer = Arc::clone(&fixture.host.admission).write_owned().await;
                let mut brief = Box::pin(handle(
                    &fixture.host,
                    &fixture.context,
                    &observer,
                    Request::GitGetBrief {
                        path: fixture.linked.clone(),
                    },
                ));
                let mut resolve = Box::pin(handle(
                    &fixture.host,
                    &fixture.context,
                    &observer,
                    Request::FolderResolve {
                        path: fixture.linked.clone(),
                    },
                ));
                let mut get_index = Box::pin(handle(
                    &fixture.host,
                    &fixture.context,
                    &observer,
                    Request::ChatsList {},
                ));
                assert!(
                    pending(&mut brief).await,
                    "Git metadata bypassed exclusive admission"
                );
                assert!(
                    pending(&mut resolve).await,
                    "folder resolution bypassed exclusive admission"
                );
                assert!(
                    pending(&mut get_index).await,
                    "index read bypassed exclusive admission"
                );
                drop(writer);
                let (brief, resolve, get_index) = tokio::join!(brief, resolve, get_index);
                assert!(matches!(brief.unwrap(), Reply::GitGetBrief(_)));
                assert!(matches!(resolve.unwrap(), Reply::FolderResolve(_)));
                assert!(matches!(get_index.unwrap(), Reply::ChatsList(_)));
                let runtime = fixture.runtime(&observer);
                runtime
                    .chats_folder_ready(fixture.linked.clone())
                    .await
                    .unwrap();
                runtime
                    .chat_close(fixture.linked.clone(), "idle".into())
                    .await
                    .unwrap();
                assert!(runtime
                    .chat_resume(fixture.linked.clone(), "unknown".into())
                    .await
                    .is_err());
                assert!(!fixture
                    .host
                    .settings_paths_watched(Path::new(&fixture.linked)));
                let parent = fixture.scratch.path().to_str().unwrap().to_owned();
                let op = GitWorktreeOp::Remove {
                    worktree_path: fixture.linked.clone(),
                    force: false,
                };
                for explicit_claim in [true, false] {
                    for path in [&fixture.main, &fixture.linked] {
                        assert!(matches!(
                            handle(
                                &fixture.host,
                                &fixture.context,
                                &observer,
                                Request::GitGetBrief { path: path.clone() },
                            )
                            .await
                            .unwrap(),
                            Reply::GitGetBrief(_)
                        ));
                    }
                    for path in ["/", parent.as_str(), fixture.linked.as_str()] {
                        assert!(matches!(
                            handle(
                                &fixture.host,
                                &fixture.context,
                                &observer,
                                Request::FolderResolve {
                                    path: path.to_owned()
                                },
                            )
                            .await
                            .unwrap(),
                            Reply::FolderResolve(_)
                        ));
                    }
                    assert!(matches!(
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderListEntries {
                                path: parent.clone(),
                                show_hidden: false
                            },
                        )
                        .await
                        .unwrap(),
                        Reply::FolderListEntries(_)
                    ));
                    assert!(matches!(
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderPathRoot {
                                path: fixture.linked.clone()
                            },
                        )
                        .await
                        .unwrap(),
                        Reply::FolderPathRoot(_)
                    ));
                    assert!(
                        observer.lock().await.folders.is_empty(),
                        "passive discovery claimed unopened folders"
                    );
                    assert!(
                        fixture.context.folders.is_empty(),
                        "passive discovery left a transport owner"
                    );
                    if explicit_claim {
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderClaim {
                                folder_path: fixture.linked.clone(),
                            },
                        )
                        .await
                        .unwrap();
                        assert!(matches!(handle(
                            &fixture.host, &fixture.context, &caller,
                            Request::GitWorktree { path: fixture.main.clone(), op: op.clone() },
                        ).await, Err(WireError::InvalidArgument { message })
                            if message.contains("window/client")));
                        assert!(Path::new(&fixture.linked).is_dir());
                        handle(
                            &fixture.host,
                            &fixture.context,
                            &observer,
                            Request::FolderRelease {
                                folder_path: fixture.linked.clone(),
                            },
                        )
                        .await
                        .unwrap();
                    } else {
                        assert!(matches!(
                            handle(
                                &fixture.host,
                                &fixture.context,
                                &caller,
                                Request::GitWorktree {
                                    path: fixture.main.clone(),
                                    op: op.clone()
                                },
                            )
                            .await
                            .unwrap(),
                            Reply::GitWorktree(GitWorktreeResult::Removed)
                        ));
                        assert!(!Path::new(&fixture.linked).exists());
                    }
                }
            });
    }

    #[test]
    fn admitted_blocking_work_outlives_response_and_does_not_reenter_reader() {
        if isolated(
            "dispatch::tests::admitted_blocking_work_outlives_response_and_does_not_reenter_reader",
        )
        .is_none()
        {
            return;
        }
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let fixture = WorktreeFixture::new();
                let session = Arc::new(paired_session("caller"));
                let folder = fixture
                    .runtime(&session)
                    .claim(&fixture.main, "path")
                    .await
                    .unwrap();
                let mut writer = Box::pin(Arc::clone(&fixture.host.admission).write_owned());
                assert!(pending(&mut writer).await);
                let (entered, started) = tokio::sync::oneshot::channel();
                let (release, resume) = std::sync::mpsc::channel();
                let host = Arc::clone(&fixture.host);
                let context = Arc::clone(&fixture.context);
                let caller = Arc::clone(&session);
                let response = tokio::spawn(async move {
                    let runtime = DispatchRuntime {
                        host: &host,
                        context: &context,
                        session: &caller,
                    };
                    runtime
                        .on_host_admitted(folder, move |host| {
                            let _ = entered.send(());
                            resume.recv_timeout(Duration::from_secs(5)).unwrap();
                            host.app_state_put("admission-result".into(), "true".into())
                        })
                        .await
                });
                tokio::time::timeout(Duration::from_secs(5), started)
                    .await
                    .unwrap()
                    .unwrap();
                response.abort();
                assert!(response.await.unwrap_err().is_cancelled());
                assert!(
                    pending(&mut writer).await,
                    "canceled response released active blocking work"
                );
                release.send(()).unwrap();
                let exclusive = tokio::time::timeout(Duration::from_secs(5), writer)
                    .await
                    .unwrap();
                assert_eq!(
                    fixture
                        .host
                        .app_state_get("admission-result".into())
                        .unwrap(),
                    Some("true".into())
                );
                drop(exclusive);
                fixture
                    .runtime(&session)
                    .folder_release(fixture.main.clone())
                    .await
                    .unwrap();
            });
    }

    #[test]
    fn descendant_owners_refuse_before_drain_and_disconnect_retains_tasks() {
        if isolated(
            "dispatch::tests::descendant_owners_refuse_before_drain_and_disconnect_retains_tasks",
        )
        .is_none()
        {
            return;
        }
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2).enable_all().build().unwrap().block_on(async {
                let fixture = WorktreeFixture::new();
                let caller = Arc::new(paired_session("caller"));
                let other = Arc::new(paired_session("other"));
                let linked = Path::new(&fixture.linked);
                fs::create_dir_all(linked.join(".axome")).unwrap();
                fs::create_dir(linked.join("sub")).unwrap();
                fs::write(linked.join(".axome/tasks.jsonc"), r#"{"version":1,"tasks":[
                    {"id":"long","label":"Long","command":"exec sh -c 'printf %s $$ > task.pid; exec sleep 60'"}
                ]}"#).unwrap();
                let runtime = fixture.runtime(&caller);
                runtime.tasks_start("retained".into(), fixture.linked.clone(), "long".into(),
                    None, 80, 24).await.unwrap();
                let fanout = fixture.context.runs.fanout("retained").unwrap();
                let (_, cancelled) = fanout.begin().unwrap();
                let (_, sibling_cancelled) = fanout.begin().unwrap();

                let unrelated = fixture.scratch.path().join("unrelated");
                fs::create_dir_all(unrelated.join(".axome")).unwrap();
                fs::copy(linked.join(".axome/tasks.jsonc"), unrelated.join(".axome/tasks.jsonc"))
                    .unwrap();
                let unrelated = unrelated.to_str().unwrap().to_owned();
                runtime.tasks_start("unrelated".into(), unrelated.clone(), "long".into(),
                    None, 80, 24).await.unwrap();
                let unrelated_fanout = fixture.context.runs.fanout("unrelated").unwrap();
                let (_, unrelated_cancelled) = unrelated_fanout.begin().unwrap();

                let pid_path = linked.join("task.pid");
                let pid = tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        if let Some(pid) = fs::read_to_string(&pid_path).ok()
                            .and_then(|pid| pid.parse::<libc::pid_t>().ok())
                        {
                            break pid;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.unwrap();
                fixture.runtime(&other).folder_claim(linked.join("sub").to_str().unwrap().into())
                    .await.unwrap();
                cleanup_session(&fixture.host, &fixture.context.folders, &caller)
                    .await.unwrap();
                assert_eq!(fixture.host.pty.run_state("retained"),
                    Some(axome_core::services::pty::PtyRunState::Live));
                let op = GitWorktreeOp::Remove { worktree_path: fixture.linked.clone(), force: true };
                let refused = runtime.git_worktree(fixture.main.clone(), op.clone()).await;
                assert!(matches!(refused, Err(WireError::InvalidArgument { message })
                    if message.contains("sub") && message.contains("window/client")));
                assert!(linked.is_dir());
                assert_eq!(fixture.host.pty.run_state("retained"),
                    Some(axome_core::services::pty::PtyRunState::Live),
                    "ownership refusal killed another client's retained task");
                assert!(Arc::ptr_eq(&fanout, &fixture.context.runs.fanout("retained").unwrap()));
                assert!(!*cancelled.borrow() && !*sibling_cancelled.borrow());
                assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "retained process was terminated");
                let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
                assert_ne!(stat.rsplit_once(')').unwrap().1.split_whitespace().next(), Some("Z"));
                fixture.runtime(&other).folder_release(linked.join("sub").to_str().unwrap().into())
                    .await.unwrap();
                // A failed start still leaves the actual folder claim to release;
                // destructive admission never subtracts the requesting client.
                assert!(matches!(runtime.tasks_start("missing".into(), fixture.linked.clone(),
                    "absent".into(), None, 80, 24).await,
                    Err(WireError::RunLaunchRejected { .. })));
                assert!(matches!(runtime.git_worktree(fixture.main.clone(), op.clone()).await,
                    Err(WireError::InvalidArgument { .. })));
                assert_eq!(fixture.host.pty.run_state("retained"),
                    Some(axome_core::services::pty::PtyRunState::Live));
                runtime.folder_release(fixture.linked.clone()).await.unwrap();
                assert_eq!(runtime.git_worktree_list(fixture.main.clone()).await.unwrap().worktrees.len(), 2);
                assert!(fixture.context.folders.is_empty(), "inventory reclaimed the route");
                assert!(matches!(runtime.git_worktree(fixture.main.clone(), op).await.unwrap(),
                    GitWorktreeResult::Removed));
                assert!(!linked.exists());
                assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "removal returned before process exit");
                assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
                assert!(fixture.host.pty.run_state("retained").is_none());
                assert!(fixture.context.runs.fanout("retained").is_none());
                assert!(*cancelled.borrow() && *sibling_cancelled.borrow());
                assert!(fanout.begin().is_none());

                assert!(Arc::ptr_eq(
                    &unrelated_fanout, &fixture.context.runs.fanout("unrelated").unwrap(),
                ));
                assert!(!*unrelated_cancelled.borrow());
                assert!(fixture.host.run_status("unrelated").unwrap().live);
                runtime.terminal_action(unrelated, "unrelated".into(), PtyKind::Task { task_id: "long".into() }, TerminalAction::Close).await.unwrap();
                assert!(fixture.context.runs.fanout("unrelated").is_none());
                assert!(*unrelated_cancelled.borrow());
                assert!(unrelated_fanout.begin().is_none());
            });
    }

    struct ResumeGit {
        fifo: Option<PathBuf>,
        entered: PathBuf,
    }

    impl Drop for ResumeGit {
        fn drop(&mut self) {
            if let Some(fifo) = self.fifo.take().filter(|_| self.entered.exists()) {
                let _ = fs::write(fifo, b"resume\n");
            }
        }
    }

    #[test]
    fn destructive_writer_outlives_response_and_fences_claim_start_and_file_read() {
        if isolated("dispatch::tests::destructive_writer_outlives_response_and_fences_claim_start_and_file_read").is_none() {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let fixture = WorktreeFixture::new();
                let session = Arc::new(paired_session("caller"));
                let real_git = Command::new("sh")
                    .args(["-c", "command -v git"])
                    .output()
                    .unwrap();
                assert!(real_git.status.success());
                let bin = fixture.scratch.path().join("bin");
                fs::create_dir(&bin).unwrap();
                let wrapper = bin.join("git");
                fs::write(
                    &wrapper,
                    "#!/bin/sh\ncase \" $* \" in\n *\" worktree remove \"*)\n\
                    printf ready > \"$AXOME_TEST_GIT_ENTERED\"\n\
                    read -r resume < \"$AXOME_TEST_GIT_FIFO\"\n ;;\nesac\n\
                    exec \"$AXOME_TEST_REAL_GIT\" \"$@\"\n",
                )
                .unwrap();
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
                let fifo = fixture.scratch.path().join("resume.fifo");
                assert!(Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .unwrap()
                    .success());
                let entered = fixture.scratch.path().join("entered");
                let real_git = std::str::from_utf8(&real_git.stdout)
                    .unwrap()
                    .trim()
                    .to_owned();
                axome_core::services::env::EnvironmentService::update_base_for_tests(|env| {
                    env.insert("AXOME_TEST_REAL_GIT".into(), real_git);
                    env.insert("AXOME_TEST_GIT_FIFO".into(), fifo.display().to_string());
                    env.insert(
                        "AXOME_TEST_GIT_ENTERED".into(),
                        entered.display().to_string(),
                    );
                    let path = format!("{}:{}", bin.display(), env["PATH"]);
                    env.insert("PATH".into(), path);
                });
                let mut resume = ResumeGit {
                    fifo: Some(fifo),
                    entered: entered.clone(),
                };
                let host = Arc::clone(&fixture.host);
                let context = Arc::clone(&fixture.context);
                let caller = Arc::clone(&session);
                let main = fixture.main.clone();
                let worktree_path = fixture.linked.clone();
                let response = tokio::spawn(async move {
                    handle(
                        &host,
                        &context,
                        &caller,
                        Request::GitWorktree {
                            path: main,
                            op: GitWorktreeOp::Remove {
                                worktree_path,
                                force: false,
                            },
                        },
                    )
                    .await
                });
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !entered.exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                response.abort();
                assert!(response.await.unwrap_err().is_cancelled());
                assert!(Arc::clone(&fixture.host.admission)
                    .try_read_owned()
                    .is_err());
                let runtime = fixture.runtime(&session);
                let mut claim = Box::pin(runtime.folder_claim(fixture.linked.clone()));
                let mut close = Box::pin(runtime.chat_close(fixture.linked.clone(), "idle".into()));
                let mut reopen =
                    Box::pin(runtime.chat_resume(fixture.linked.clone(), "idle".into()));
                let mut start = Box::pin(runtime.tasks_start(
                    "late".into(),
                    fixture.linked.clone(),
                    "any".into(),
                    None,
                    80,
                    24,
                ));
                let mut file =
                    Box::pin(runtime.file_read(fixture.linked.clone(), "tracked.txt".into()));
                assert!(pending(&mut claim).await);
                assert!(pending(&mut close).await);
                assert!(pending(&mut reopen).await);
                assert!(pending(&mut start).await);
                assert!(pending(&mut file).await);
                assert!(session.lock().await.folders.is_empty());
                let fifo = resume.fifo.take().unwrap();
                tokio::task::spawn_blocking(move || fs::write(fifo, b"resume\n"))
                    .await
                    .unwrap()
                    .unwrap();
                // Fair admission grants these queued readers before the next
                // writer. Poll them too so they revalidate the removed root and
                // release their permits instead of parking an unpolled grant.
                let (claimed, started, read, closed, reopened, exclusive) =
                    tokio::time::timeout(Duration::from_secs(5), async {
                        tokio::join!(
                            claim,
                            start,
                            file,
                            close,
                            reopen,
                            Arc::clone(&fixture.host.admission).write_owned(),
                        )
                    })
                    .await
                    .unwrap();
                assert!(!Path::new(&fixture.linked).exists());
                drop(exclusive);
                closed.unwrap();
                assert!(matches!(reopened, Err(WireError::FolderMissing { .. })));
                assert!(matches!(claimed, Err(WireError::FolderMissing { .. })));
                assert!(matches!(started, Err(WireError::FolderMissing { .. })));
                assert!(matches!(read, Err(WireError::FolderMissing { .. })));
                assert!(session.lock().await.folders.is_empty());
                assert!(fixture.context.folders.is_empty());
            });
    }
}
