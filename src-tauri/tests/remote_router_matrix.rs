//! Routed operations use the daemon; desktop settings and catalog stay local.

use crate::common;

use axome_core::{
    errors::ApiError,
    events::{EventSink, HostEvent},
    services::pty::{PtyView, PtyViewSubscriber, PtyWindow},
    Host,
};
use axome_lib::host_events::DesktopEvent;
use axome_lib::router::{Target, WorkspaceRouter};
use axome_protocol::folder::{PathRootKind, SavedProject};
use axome_protocol::rpc::{Open, Reply, Request, Response, WireError};
use axome_protocol::{
    chat::ChatEvent,
    lsp::LspEvent,
    pty::{PtyKind, TerminalAction},
    settings::TypographySettings,
};
use axome_remote::{
    tls::server_config,
    wire::{read_frame, write_frame},
    Identity, RemoteClient,
};
use axome_server::ServerHandle;
use std::{
    fs, future::Future, io::ErrorKind, net::UdpSocket, path::PathBuf, sync::Arc, time::Duration,
};
use tempfile::TempDir;
use tokio::sync::mpsc;

#[path = "../../src-crates/axome-server/tests/support/chat_worktree.rs"]
mod chat_worktree;
use chat_worktree::{add_linked_worktree, seed_chat, SESSION_ID};

/// Names nothing that exists. A routed operation therefore fails on the daemon
/// instead of mutating a real workspace, and a fall-through to the desktop's
/// own host still shows up as a `axome://` path in the error.
const PROBE: &str = "axome-matrix-probe";

/// One daemon and one desktop configuration for this binary, owned by the
/// runtime that also serves the daemon. The server runs as tasks on that
/// runtime: if it outlived the runtime it was started on, every later call
/// would talk to a daemon whose tasks no longer run.
struct Fixture {
    root: TempDir,
    server: ServerHandle,
    endpoint: quinn::Endpoint,
    identity: Identity,
}

impl Fixture {
    async fn start(root: TempDir) -> anyhow::Result<Self> {
        let (server, identity, _) = common::start_loop(root.path()).await?;

        Ok(Self {
            root,
            server,
            endpoint: quinn::Endpoint::client("0.0.0.0:0".parse()?)?,
            identity,
        })
    }

    async fn client(&self) -> anyhow::Result<RemoteClient> {
        Ok(RemoteClient::connect(
            &self.endpoint,
            self.server.local_addr,
            &self.identity,
            self.server.fingerprint,
        )
        .await?)
    }

    /// Stops the daemon while its runtime is still alive, then releases the
    /// scratch directory.
    async fn shutdown(self) {
        self.server.shutdown().await;
    }

    /// A throwaway repository plus the desktop that reaches it over the loop
    /// server. Each test gets its own so mutations cannot collide.
    fn workspace(&self, name: &str) -> anyhow::Result<Workspace> {
        let path = self.root.path().join(name);
        common::init_repo(&path)?;

        let (send, events) = mpsc::unbounded_channel();
        let sink: EventSink<DesktopEvent> =
            Arc::new(move |event| send.send(event).map_err(|error| error.to_string()));
        let desktop = Arc::clone(&sink);
        let mut dirs = axome_core::HostDirs::under(self.root.path());
        dirs.data = dirs.data.join(name);
        let host = Arc::new(Host::new(
            axome_core::HostOptions::new(dirs, "test.db"),
            Arc::new(move |event| desktop(DesktopEvent::Host(event))),
        )?);
        let router = WorkspaceRouter::with_events(Arc::clone(&host), sink);
        let remote = format!("axome://loop{}", path.display());
        Ok(Workspace {
            host,
            router,
            remote,
            path,
            events,
        })
    }
}

struct Workspace {
    host: Arc<Host>,
    router: WorkspaceRouter,
    /// The `axome://` URI the frontend would hand every command.
    remote: String,
    path: PathBuf,
    events: mpsc::UnboundedReceiver<DesktopEvent>,
}

/// Every call is bounded, so a daemon that stops answering names the operation
/// it died on instead of hanging the gate.
const OP_TIMEOUT: Duration = Duration::from_secs(20);

/// Covers a hang outside an individual RPC, including setup and event waits.
const SUITE_TIMEOUT: Duration = Duration::from_secs(180);

async fn bounded<T>(method: &str, operation: impl Future<Output = T>) -> T {
    match tokio::time::timeout(OP_TIMEOUT, operation).await {
        Ok(value) => value,
        Err(_) => panic!("{method} never answered within {OP_TIMEOUT:?}"),
    }
}

/// A routed call may fail — an empty probe path is meant to fail — but it must
/// fail on the host that owns the folder. Three shapes say it did not: a remote
/// URI in the message (the desktop's own `Host` got the path), a local
/// `Folder not found` for the workspace (the same fall-through with the scheme
/// stripped), and the router's own connectivity errors (the call never left
/// this machine).
fn assert_routed<T>(method: &str, result: Result<T, ApiError>) {
    let Err(error) = result else {
        return;
    };
    let message = error.to_string();
    assert!(
        !message.contains("axome://"),
        "{method} handed a remote URI to a local host: {message}"
    );
    if let ApiError::NotFound(detail) = &error {
        // The daemon owns the workspace and resolves it; only this machine's
        // host can miss it. `PROBE` names a folder that exists on neither, so a
        // miss on that one is a genuine routed failure.
        assert!(
            !detail.starts_with("Folder not found") || detail.contains(PROBE),
            "{method} resolved the workspace on this machine: {message}"
        );
    }
    for unreachable in ["Unknown remote server", "client identity"] {
        assert!(
            !message.contains(unreachable),
            "{method} never reached the daemon: {message}"
        );
    }
    // Connection, transport and identity failures are the only errors the
    // router prefixes with the server name; an answer from the daemon carries
    // the daemon's own message.
    assert!(
        !matches!(&error, ApiError::Remote(detail) if detail.starts_with("loop: ")),
        "{method} could not reach the daemon: {message}"
    );
}

async fn run_fixture(
    test_path: &str,
    run: impl for<'a> FnOnce(
        &'a Fixture,
    ) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + 'a>>,
) -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let fixture = Fixture::start(root).await?;
    let outcome = tokio::time::timeout(SUITE_TIMEOUT, run(&fixture)).await;
    fixture.shutdown().await;
    outcome.unwrap_or_else(|_| panic!("{test_path} did not finish within {SUITE_TIMEOUT:?}"))
}

macro_rules! matrix_test {
    ($name:ident, $scenario:ident) => {
        #[test]
        fn $name() -> anyhow::Result<()> {
            let test_path = concat!("remote_router_matrix::", stringify!($name));
            let Some(_) = common::isolated_home(test_path) else {
                return Ok(());
            };
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(run_fixture(test_path, |fixture| {
                    Box::pin($scenario(fixture))
                }))
        }
    };
}

matrix_test!(
    matrix_projects_and_active_work_list,
    projects_and_active_work_list
);
matrix_test!(
    matrix_passive_discovery_does_not_claim_remote_worktrees,
    passive_discovery_does_not_claim_remote_worktrees
);
matrix_test!(
    matrix_remote_chat_close_after_worktree_removal,
    remote_chat_close_after_worktree_removal
);
matrix_test!(
    matrix_remote_spawn_arms_and_workspace_uris,
    remote_spawn_arms_and_workspace_uris
);
matrix_test!(
    matrix_remote_file_rename_emits_desktop_file_moved,
    remote_file_rename_emits_desktop_file_moved
);
matrix_test!(
    matrix_remote_paste_stays_on_source_host,
    remote_paste_stays_on_source_host
);
matrix_test!(
    matrix_settings_effective_merges_desktop_sections,
    settings_effective_merges_desktop_sections
);
matrix_test!(
    matrix_local_only_ops_stay_on_desktop,
    local_only_ops_stay_on_desktop
);

async fn passive_discovery_does_not_claim_remote_worktrees(
    fixture: &Fixture,
) -> anyhow::Result<()> {
    use axome_protocol::git::{GitWorktreeOp, GitWorktreeResult};
    let workspace = fixture.workspace("passive-discovery")?;
    for args in [
        &["add", "hello.txt"][..],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--quiet",
            "-m",
            "initial",
        ][..],
    ] {
        assert!(std::process::Command::new("git")
            .current_dir(&workspace.path)
            .args(args)
            .status()?
            .success());
    }
    let linked = fixture.root.path().join("passive-discovery-linked");
    assert!(std::process::Command::new("git")
        .current_dir(&workspace.path)
        .args(["worktree", "add", "--quiet", "--detach"])
        .arg(&linked)
        .arg("HEAD")
        .status()?
        .success());
    let remote_linked = Target::remote_uri("loop", linked.to_str().unwrap());
    let router = &workspace.router;
    let probe = async {
        router.git_get_brief(workspace.remote.clone()).await?;
        router.git_get_brief(remote_linked.clone()).await?;
        router.folder_resolve(remote_linked.clone()).await?;
        router.folder_resolve("axome://loop/".into()).await?;
        router
            .folder_list_entries(
                Target::remote_uri("loop", fixture.root.path().to_str().unwrap()),
                false,
            )
            .await?;
        router.folder_path_root(remote_linked.clone()).await?;
        anyhow::Ok(())
    };
    probe.await?;
    let client = fixture.client().await?;
    let request = || Request::GitWorktree {
        path: workspace.path.to_str().unwrap().into(),
        op: GitWorktreeOp::Remove {
            worktree_path: linked.to_str().unwrap().into(),
            force: false,
        },
    };
    // An explicit folder claim blocks removal from another connection;
    // passive project discovery must not retain a claim.
    router.claim_folder(remote_linked.clone()).await?;
    assert!(matches!(
        client.call(&request()).await,
        Err(axome_remote::RemoteError::Wire(
            axome_protocol::rpc::WireError::InvalidArgument { .. }
        ))
    ));
    router.release_folder_strict(remote_linked.clone()).await?;
    assert!(router.close_remote_for_test("loop").await);
    router.git_get_brief(remote_linked.clone()).await?;
    router.folder_resolve(remote_linked).await?;
    assert!(matches!(
        client
            .call_as(&request(), axome_protocol::rpc::Reply::git_worktree)
            .await?,
        GitWorktreeResult::Removed
    ));
    assert!(!linked.exists());
    Ok(())
}

async fn remote_chat_close_after_worktree_removal(fixture: &Fixture) -> anyhow::Result<()> {
    use axome_protocol::git::{GitWorktreeOp, GitWorktreeResult};

    async fn attach(
        router: &WorkspaceRouter,
        id: &str,
        folder_path: &str,
    ) -> anyhow::Result<mpsc::UnboundedReceiver<ChatEvent>> {
        let (send, mut events) = mpsc::unbounded_channel();
        router
            .chat_attach(
                id.into(),
                folder_path.into(),
                SESSION_ID.into(),
                Arc::new(move |event| send.send(event).map_err(|error| error.to_string())),
                "workbench".into(),
            )
            .await?;
        let attached = bounded("attached chat snapshot", events.recv()).await;
        assert!(
            matches!(&attached, Some(ChatEvent::Snapshot { state }) if !state.read_only && state.session_id == SESSION_ID),
            "expected live chat snapshot, got {attached:?}"
        );
        Ok(events)
    }

    async fn listed(router: &WorkspaceRouter, server: Option<&str>) -> anyhow::Result<bool> {
        Ok(router
            .active_work_list(server)
            .await?
            .expect("connected host")
            .chats
            .iter()
            .any(|row| row.session_id == SESSION_ID))
    }

    async fn close(
        router: &WorkspaceRouter,
        folder: String,
        events: &mut mpsc::UnboundedReceiver<ChatEvent>,
    ) -> anyhow::Result<()> {
        router.chat_close(folder, SESSION_ID.into()).await?;
        bounded("explicit close reached the attached chat", async {
            while let Some(event) = events.recv().await {
                if let ChatEvent::Closed { message, missing } = event {
                    assert!(!missing);
                    assert_eq!(message, "Session closed");
                    return Ok(());
                }
            }
            anyhow::bail!("chat stream ended without host close event")
        })
        .await
    }

    let workspace = fixture.workspace("chat-close")?;
    let root = fixture.root.path();
    let linked = root.join("chat-close-linked");
    add_linked_worktree(&workspace.path, &linked)?;
    let desktop_dirs = axome_core::HostDirs::under(root);
    seed_chat(
        &desktop_dirs.config,
        &desktop_dirs.data.join("chat-close"),
        &workspace.path,
    )?;
    seed_chat(
        &root.join("server-config"),
        &root.join("server-data"),
        &linked,
    )?;
    let folder = fs::canonicalize(&linked)?.to_str().unwrap().to_owned();
    let local = fs::canonicalize(&workspace.path)?
        .to_str()
        .unwrap()
        .to_owned();
    let remote = Target::remote_uri("loop", &folder);
    let router = &workspace.router;
    let mut remote_chat = attach(router, "remote-chat-view", &remote).await?;
    let mut local_chat = attach(router, "local-chat-view", &local).await?;

    // Release the owning desktop connection's claim without detaching the chat.
    // A second paired client then removes the worktree through the daemon.
    router.release_folder_strict(remote.clone()).await?;
    let remover = fixture.client().await?;
    let request = Request::GitWorktree {
        path: local.clone(),
        op: GitWorktreeOp::Remove {
            worktree_path: folder,
            force: false,
        },
    };
    assert!(matches!(
        remover.call_as(&request, Reply::git_worktree).await?,
        GitWorktreeResult::Removed
    ));
    assert!(!linked.exists());
    assert!(
        listed(router, Some("loop")).await?,
        "removing the worktree stopped the chat"
    );

    close(router, remote, &mut remote_chat).await?;
    assert!(
        !listed(router, Some("loop")).await?,
        "the daemon still lists the closed chat"
    );
    assert!(
        listed(router, None).await?,
        "remote close affected the desktop's same-ID chat"
    );
    close(router, local, &mut local_chat).await
}

async fn projects_and_active_work_list(fixture: &Fixture) -> anyhow::Result<()> {
    let unconnected = UdpSocket::bind("127.0.0.1:0")?;
    unconnected.set_nonblocking(true)?;
    let settings_path = axome_core::HostDirs::under(fixture.root.path())
        .config
        .join("settings.jsonc");
    let mut settings: serde_json::Value = serde_json::from_slice(&fs::read(&settings_path)?)?;
    settings["remotes"]["unconnected"] = serde_json::json!({
        "address": unconnected.local_addr()?.to_string(),
        "fingerprint": fixture.server.fingerprint.to_string(),
    });
    fs::write(&settings_path, serde_json::to_vec(&settings)?)?;

    let workspace = fixture.workspace("projects-active-work")?;
    let router = &workspace.router;
    let local_dir = fs::canonicalize(&workspace.path)?;
    let local_str = local_dir.to_string_lossy().into_owned();
    let remote = workspace.remote.clone();

    let remote_project = format!("axome://loop{local_str}");
    let added = router.project_add(local_str.clone()).await?;
    assert!(added.iter().any(|p| p.path == local_str));
    let added = router.project_add(remote_project.clone()).await?;
    assert!(added.iter().any(|p| p.path == remote_project));
    let listed = router.projects_list().await?;
    assert!(listed.len() >= 2);
    let after_remove = router.project_remove(remote_project.clone()).await?;
    assert!(!after_remove.iter().any(|p| p.path == remote_project));

    assert_eq!(router.active_work_servers().await?, ["loop", "unconnected"]);
    // `loop` starts out unconnected, then answers successfully with no work.
    assert!(
        bounded("unconnected loop", router.active_work_list(Some("loop")))
            .await?
            .is_none()
    );
    bounded("connect loop", router.file_read(remote, "hello.txt".into())).await?;
    let snapshot = bounded(
        "empty active_work_list",
        router.active_work_list(Some("loop")),
    )
    .await?
    .expect("connected peer replies with an empty snapshot");
    assert!(snapshot.chats.is_empty() && snapshot.terminals.is_empty());
    let direct = fixture
        .client()
        .await?
        .call_as(&Request::ActiveWorkList {}, Reply::active_work_list)
        .await?;
    assert!(direct.chats.is_empty() && direct.terminals.is_empty());

    // Pairing caches a live connection without subscribing to events. The
    // peer stays connected while returning an error and then a wrong variant.
    let identity = Identity::load_or_generate(&fixture.root.path().join("failing"), "server")?;
    let endpoint = quinn::Endpoint::server(server_config(&identity)?, "127.0.0.1:0".parse()?)?;
    let link = format!(
        "axome-pair://{}/{}/token",
        endpoint.local_addr()?,
        identity.fingerprint()
    );
    let failing_peer = tokio::spawn(async move {
        let connection = endpoint.accept().await.expect("pairing connection").await?;
        let replies: [Response; 3] = [
            Ok(Reply::Pair(())),
            Err(WireError::Internal {
                message: "list failed".into(),
            }),
            Ok(Reply::Pair(())),
        ];
        for (index, reply) in replies.iter().enumerate() {
            let (mut send, mut recv) = connection.accept_bi().await?;
            let open = read_frame::<Open>(&mut recv).await?;
            if index == 0 {
                assert!(matches!(open, Open::Rpc(Request::Pair { .. })));
            } else {
                assert!(matches!(open, Open::Rpc(Request::ActiveWorkList {})));
            }
            write_frame(&mut send, reply).await?;
            send.finish()?;
        }
        connection.closed().await;
        Ok::<_, anyhow::Error>(())
    });
    bounded(
        "pair failing peer",
        router.pair_remote(&link, "failing", false),
    )
    .await?;

    // Keep the local path unchanged and qualify the daemon's path.
    for (run_id, folder) in [
        ("local-shell", &local_str),
        ("remote-shell", &remote_project),
    ] {
        router
            .shell_start(run_id.into(), folder.clone(), None, 80, 24, terminal_view())
            .await?;
    }

    // The desktop reserves the remote run ID for input routing, but only the
    // daemon lists it as active work.
    assert!(workspace.host.pty.run_state("remote-shell").is_some());
    assert_eq!(workspace.host.pty.live_run_ids(), ["local-shell"]);
    for query in ["failed reply", "invalid reply"] {
        assert!(bounded(query, router.active_work_list(Some("failing")))
            .await
            .is_err());
    }
    for (server, run_id, folder) in [
        (None, "local-shell", &local_str),
        (Some("loop"), "remote-shell", &remote_project),
    ] {
        let snapshot = bounded("healthy active_work_list", router.active_work_list(server))
            .await?
            .expect("connected authority replies");
        let rows: Vec<_> = snapshot
            .terminals
            .iter()
            .map(|row| (row.run_id.as_str(), row.folder_path.as_str()))
            .collect();
        assert_eq!(rows, [(run_id, folder.as_str())]);
    }
    assert!(router.close_remote_for_test("failing").await);
    bounded("failing peer shutdown", failing_peer).await??;
    for server in ["failing", "unconnected"] {
        assert!(bounded(
            "unreachable authority",
            router.active_work_list(Some(server))
        )
        .await?
        .is_none());
    }
    assert_eq!(
        unconnected.recv(&mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock,
        "listing active work must not send any packets to the unconnected peer"
    );

    common::close_shell(&router, "local-shell", &local_str).await?;
    common::close_shell(&router, "remote-shell", &remote_project).await?;
    Ok(())
}

fn terminal_view() -> PtyViewSubscriber {
    PtyViewSubscriber {
        view: PtyView {
            window: PtyWindow::new("matrix-window".into()),
            id: "terminal".into(),
        },
        cursor: Default::default(),
        sink: Arc::new(|_| Ok(())),
    }
}

matrix_test!(matrix_remote_stop_without_proxy, remote_stop_without_proxy);

async fn remote_stop_without_proxy(fixture: &Fixture) -> anyhow::Result<()> {
    let workspace = fixture.workspace("stop-without-proxy")?;
    let folder = workspace.path.to_string_lossy().into_owned();
    let router = &workspace.router;
    let client = fixture.client().await?;
    let id = "remote-stop-no-proxy";
    let daemon_lists_run = || async {
        let work = bounded(
            "daemon active_work_list",
            client.call_as(&Request::ActiveWorkList {}, Reply::active_work_list),
        )
        .await?;
        Ok::<_, anyhow::Error>(work.terminals.iter().any(|terminal| terminal.run_id == id))
    };
    let unknown = bounded(
        "stop unknown remote shell",
        common::close_shell(router, id, &workspace.remote),
    )
    .await;
    assert!(
        unknown.is_ok(),
        "closing an unknown run returned {unknown:?}"
    );
    bounded(
        "daemon shell_start",
        client.call_as(
            &Request::ShellStart {
                run_id: id.into(),
                folder_path: folder.clone(),
                preset: None,
                cols: 80,
                rows: 24,
            },
            Reply::shell_start,
        ),
    )
    .await?;
    assert!(
        daemon_lists_run().await?,
        "the shell must start on the daemon"
    );
    assert_eq!(router.server_for_run(id), None);
    let wrong_folder = fixture.root.path().join("wrong-stop-folder");
    fs::create_dir(&wrong_folder)?;
    let error = bounded(
        "stop remote shell in wrong folder",
        router.terminal_action(
            Target::remote_uri("loop", &wrong_folder.to_string_lossy()),
            id.into(),
            PtyKind::Shell { preset: None },
            TerminalAction::Close,
        ),
    )
    .await;
    assert!(
        matches!(error, Err(ApiError::InvalidArgument(_))),
        "wrong folder returned {error:?}"
    );
    assert!(
        daemon_lists_run().await?,
        "wrong folder must leave the daemon run live"
    );
    let error = bounded(
        "stop remote shell as task",
        router.terminal_action(
            workspace.remote.clone(),
            id.into(),
            PtyKind::Task {
                task_id: "wrong".into(),
            },
            TerminalAction::Close,
        ),
    )
    .await;
    assert!(
        matches!(error, Err(ApiError::InvalidArgument(_))),
        "wrong kind returned {error:?}"
    );
    assert!(
        daemon_lists_run().await?,
        "wrong kind must leave the daemon run live"
    );
    router
        .shell_start(id.into(), folder.clone(), None, 80, 24, terminal_view())
        .await?;
    bounded(
        "stop unattached remote shell",
        common::close_shell(router, id, &workspace.remote),
    )
    .await?;
    // RunStatus would wait for the per-run gate and could hide an early reply.
    assert!(
        !daemon_lists_run().await?,
        "stop returned before the daemon removed the shell"
    );
    assert_eq!(
        router.server_for_run(id),
        None,
        "stop must not create a proxy"
    );
    assert!(
        router.run_status(id.into()).await?.live,
        "stop must not hit the same ID on desktop"
    );
    common::close_shell(router, id, &folder).await?;
    let attach = router
        .pty_attach_view(
            id.into(),
            workspace.remote,
            PtyKind::Shell { preset: None },
            80,
            24,
            terminal_view(),
        )
        .await;
    assert!(
        matches!(attach, Err(ApiError::NotFound(_))),
        "stopped remote attach returned {attach:?}"
    );
    Ok(())
}

async fn remote_spawn_arms_and_workspace_uris(fixture: &Fixture) -> anyhow::Result<()> {
    let workspace = fixture.workspace("matrix-repo")?;
    let router = &workspace.router;
    let remote = workspace.remote.clone();
    // Prove the pairing and the daemon before reading anything into failures
    // of individual operations below.
    assert_eq!(
        bounded(
            "file_read",
            router.file_read(remote.clone(), "hello.txt".to_owned())
        )
        .await?
        .content,
        "sentinel\n"
    );

    let folder_file = bounded(
        "settings_open_folder_file",
        router.settings_open_folder_file(remote.clone()),
    )
    .await?;
    assert!(
        folder_file.path.starts_with("axome://loop/"),
        "folder settings on a remote workspace must name the daemon's file: {}",
        folder_file.path
    );
    assert!(folder_file.path.ends_with(".axome/settings.jsonc"));
    assert!(
        fs::read_dir(workspace.path.join(".axome")).is_ok(),
        "the daemon must have created the folder settings file"
    );
    // Watchers are subscriptions, not probes: they must succeed on the daemon.
    // Releasing the folder afterwards drops the claim, so a reconnect does not
    // re-subscribe watchers nothing is listening to.
    bounded(
        "files_watch_dirs",
        router.files_watch_dirs(
            "matrix".to_owned(),
            remote.clone(),
            // The workspace root, relative to the folder the daemon opened.
            vec![String::new()],
        ),
    )
    .await?;
    bounded("git_watch", router.git_watch(remote.clone(), |_| true)).await?;
    router.release_folder(&remote);

    // Starts name a task and a language server that exist on no
    // host, so the daemon refuses each before it spawns anything: the routing
    // is proven without leaking a process.
    let discard_lsp: EventSink<LspEvent> = Arc::new(|_| Ok(()));
    let task = bounded(
        "tasks_start",
        router.tasks_start(
            format!("{PROBE}-task"),
            remote.clone(),
            PROBE.to_owned(),
            None,
            80,
            24,
            terminal_view(),
        ),
    )
    .await;
    assert!(
        task.is_err(),
        "an unknown task must not spawn a run on the daemon"
    );
    assert_routed("tasks_start", task);
    let language_server = bounded(
        "lsp_start",
        router.lsp_start(
            None,
            format!("{PROBE}-lsp"),
            remote.clone(),
            PROBE.to_owned(),
            remote.clone(),
            discard_lsp,
        ),
    )
    .await;
    assert!(
        language_server.is_err(),
        "an unknown server definition must not spawn a language server on the daemon"
    );
    assert_routed("lsp_start", language_server);

    Ok(())
}

async fn remote_file_rename_emits_desktop_file_moved(fixture: &Fixture) -> anyhow::Result<()> {
    let mut workspace = fixture.workspace("rename-repo")?;
    // The router echoes the URI it was given, so window claims keep matching.
    let folder = Target::remote_uri("loop", &workspace.path.to_string_lossy());

    bounded(
        "file_rename",
        workspace.router.file_rename(
            workspace.remote.clone(),
            "hello.txt".to_owned(),
            "renamed.txt".to_owned(),
        ),
    )
    .await?;
    assert!(workspace.path.join("renamed.txt").exists());

    let moved = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match workspace.events.recv().await.expect("event channel closed") {
                DesktopEvent::Host(HostEvent::FileMoved {
                    folder_path,
                    old_path,
                    new_path,
                    replace_destination,
                }) => return (folder_path, old_path, new_path, replace_destination),
                _ => continue,
            }
        }
    })
    .await
    .expect("remote rename must emit a desktop FileMoved event");

    assert_eq!(moved.0, PathBuf::from(&folder));
    assert_eq!(moved.1, PathBuf::from(format!("{folder}/hello.txt")));
    assert_eq!(moved.2, PathBuf::from(format!("{folder}/renamed.txt")));
    assert!(!moved.3);

    bounded(
        "file_delete",
        workspace
            .router
            .file_delete(workspace.remote.clone(), "renamed.txt".to_owned(), true),
    )
    .await?;
    let deleted = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let DesktopEvent::Host(HostEvent::FileDeleted(path)) =
                workspace.events.recv().await.expect("event channel closed")
            {
                return path;
            }
        }
    })
    .await
    .expect("remote delete must emit a desktop FileDeleted event");
    assert_eq!(deleted, PathBuf::from(format!("{folder}/renamed.txt")));

    Ok(())
}

/// File clipboard references stay on their owning host: same-host copies and
/// moves run entirely on the daemon, while local and cross-host paths never
/// reach it.
async fn remote_paste_stays_on_source_host(fixture: &Fixture) -> anyhow::Result<()> {
    let workspace = fixture.workspace("paste-repo")?;
    let local_source = workspace
        .path
        .join("hello.txt")
        .to_string_lossy()
        .into_owned();
    let remote_source = format!("axome://loop{local_source}");
    fs::create_dir(workspace.path.join("copies"))?;
    fs::create_dir(workspace.path.join("moved"))?;

    let copied = bounded(
        "file_paste copy",
        workspace.router.file_paste(
            workspace.remote.clone(),
            "copies".to_owned(),
            "copy".to_owned(),
            vec![remote_source.clone()],
            "auto_rename".to_owned(),
            None,
            true,
        ),
    )
    .await?;
    assert_eq!(copied[0].source, remote_source);
    assert_eq!(copied[0].destination, "copies/hello.txt");
    assert_eq!(
        fs::read_to_string(workspace.path.join("copies/hello.txt"))?,
        "sentinel\n"
    );

    let moved = bounded(
        "file_paste cut",
        workspace.router.file_paste(
            workspace.remote.clone(),
            "moved".to_owned(),
            "cut".to_owned(),
            vec![remote_source],
            "auto_rename".to_owned(),
            None,
            true,
        ),
    )
    .await?;
    assert_eq!(moved[0].destination, "moved/hello.txt");
    assert!(!workspace.path.join("hello.txt").exists());
    assert_eq!(
        fs::read_to_string(workspace.path.join("moved/hello.txt"))?,
        "sentinel\n"
    );

    let refused = bounded(
        "file_paste local source",
        workspace.router.file_paste(
            workspace.remote.clone(),
            String::new(),
            "copy".to_owned(),
            vec![local_source],
            "overwrite".to_owned(),
            None,
            true,
        ),
    )
    .await
    .expect_err("a local clipboard source must not reach the daemon");
    assert!(matches!(refused, ApiError::Remote(_)), "{refused:?}");

    let cross_host = bounded(
        "file_paste cross-host source",
        workspace.router.file_paste_collisions(
            workspace.remote.clone(),
            String::new(),
            vec!["axome://other/srv/repo/hello.txt".to_owned()],
        ),
    )
    .await
    .expect_err("a source from another server must not reach this daemon");
    assert!(matches!(cross_host, ApiError::Remote(_)), "{cross_host:?}");

    let into_local = bounded(
        "file_paste remote source into local workspace",
        workspace.router.file_paste_collisions(
            workspace.path.to_string_lossy().into_owned(),
            String::new(),
            vec!["axome://loop/srv/repo/hello.txt".to_owned()],
        ),
    )
    .await
    .expect_err("a remote clipboard source must not paste into a local workspace");
    assert!(matches!(into_local, ApiError::Remote(_)), "{into_local:?}");

    Ok(())
}

async fn settings_effective_merges_desktop_sections(fixture: &Fixture) -> anyhow::Result<()> {
    let workspace = fixture.workspace("settings-repo")?;
    fs::create_dir_all(workspace.path.join(".axome"))?;
    fs::write(
        workspace.path.join(".axome/settings.jsonc"),
        r#"{"typography":{"codeFontSize":11},"nix":{"evalTimeoutSecs":123}}"#,
    )?;
    bounded(
        "settings_set_typography",
        workspace
            .router
            .settings_set_typography(TypographySettings {
                code_font_size: 17,
                ..TypographySettings::default()
            }),
    )
    .await?;

    let effective = bounded(
        "settings_get_effective",
        workspace
            .router
            .settings_get_effective(Some(workspace.remote.clone())),
    )
    .await?;

    assert_eq!(
        effective.settings.typography.code_font_size, 17,
        "typography is a desktop section: the window the user is in owns it"
    );
    assert_eq!(
        effective.settings.nix.eval_timeout_secs, 123,
        "host sections must resolve on the daemon that runs the folder"
    );
    assert!(effective.settings.remotes.contains_key("loop"));

    Ok(())
}

/// A second daemon event on a distinct folder brackets the catalog mutation in
/// its broadcast stream. Observing it proves the desktop sink has processed
/// the intervening remote event; no sleep-based absence check is needed.
async fn local_only_ops_stay_on_desktop(fixture: &Fixture) -> anyhow::Result<()> {
    let mut workspace = fixture.workspace("local-only-repo")?;
    let router = &workspace.router;
    let client = fixture.client().await?;
    let key = "desktop-matrix".to_owned();
    let formatted = "{\n  \"marker\": \"desktop\"\n}\n".to_owned();
    bounded(
        "app_state_put",
        router.app_state_put(key.clone(), formatted.clone()),
    )
    .await?;
    assert_eq!(
        bounded(
            "app_state_get",
            tokio::task::spawn_blocking({
                let host = Arc::clone(&workspace.host);
                let key = key.clone();
                move || host.app_state_get(key)
            })
        )
        .await??,
        Some(formatted.clone()),
        "router must persist exact opaque bytes to desktop Host DB"
    );
    assert_eq!(
        bounded(
            "daemon app_state_get",
            client.call(&Request::AppStateGet { key: key.clone() }),
        )
        .await?
        .app_state_get()
        .map_err(axome_remote::RemoteError::Wire)?,
        None,
        "router's local-only KV write must not reach daemon DB"
    );
    bounded("app_state_delete", router.app_state_delete(key.clone())).await?;
    assert_eq!(
        bounded(
            "app_state_get deleted",
            tokio::task::spawn_blocking({
                let host = Arc::clone(&workspace.host);
                move || host.app_state_get(key)
            })
        )
        .await??,
        None
    );

    let local_uri = "axome://loop/srv/opaque folder/%2F?literal".to_owned();
    let paths = |folders: Vec<SavedProject>| -> Vec<String> {
        folders.into_iter().map(|folder| folder.path).collect()
    };
    assert_eq!(
        bounded("projects_list", router.projects_list()).await?,
        Vec::<SavedProject>::new()
    );
    let touched = bounded("project_touch", router.project_touch(local_uri.clone())).await?;
    assert_eq!(touched[0].added_at, touched[0].last_opened_at);
    assert_eq!(paths(touched.clone()), vec![local_uri.clone()]);
    match bounded("desktop project event", workspace.events.recv()).await {
        Some(DesktopEvent::Host(HostEvent::ProjectsChanged(folders))) => {
            assert_eq!(folders, touched)
        }
        Some(_) => panic!("desktop project mutation emitted wrong event"),
        None => panic!("desktop event sink closed"),
    }
    assert_eq!(
        bounded(
            "projects_list persisted",
            tokio::task::spawn_blocking({
                let host = Arc::clone(&workspace.host);
                move || host.projects_list()
            })
        )
        .await??,
        touched
    );
    assert!(
        client
            .call(&Request::ProjectsList {})
            .await?
            .projects_list()
            .map_err(axome_remote::RemoteError::Wire)?
            .is_empty(),
        "desktop touch must not reach the daemon"
    );

    let home = PathBuf::from(std::env::var_os("HOME").expect("isolated HOME missing"));
    let local_path = home.join("local-path-root");
    fs::create_dir(&local_path)?;
    let root = bounded(
        "folder_path_root local",
        router.folder_path_root(local_path.to_string_lossy().into_owned()),
    )
    .await?;
    assert_eq!(root.path, home.to_string_lossy().as_ref());
    let remote_path = Target::remote_uri("loop", &local_path.to_string_lossy());
    let root = bounded(
        "folder_path_root remote",
        router.folder_path_root(remote_path),
    )
    .await?;
    assert_eq!(
        root.path,
        Target::remote_uri("loop", &home.to_string_lossy())
    );
    assert!(matches!(root.kind, PathRootKind::Home));
    assert_eq!(root.label, "Home");

    // NixClear synchronously publishes a folder-scoped remote event. Retry
    // readiness while the router's event subscription opens, then use a
    // different folder for the post-mutation marker so no old event can
    // masquerade as the barrier.
    bounded("remote event subscription readiness", async {
        let mut retry = tokio::time::interval(Duration::from_millis(100));
        loop {
            retry.tick().await;
            router.nix_clear(workspace.remote.clone()).await?;
            while let Ok(event) = workspace.events.try_recv() {
                if let DesktopEvent::Host(HostEvent::NixChanged(path)) = event {
                    if path == workspace.remote {
                        return anyhow::Ok(());
                    }
                }
            }
            if let Ok(Some(DesktopEvent::Host(HostEvent::NixChanged(path)))) =
                tokio::time::timeout(Duration::from_millis(100), workspace.events.recv()).await
            {
                if path == workspace.remote {
                    return anyhow::Ok(());
                }
            }
        }
    })
    .await?;
    let remote_project = "axome://remote-only/not-a-desktop-path".to_owned();
    assert_eq!(
        bounded(
            "daemon project_touch",
            client.call(&Request::ProjectTouch {
                path: remote_project.clone(),
            }),
        )
        .await?
        .project_touch()
        .map_err(axome_remote::RemoteError::Wire)?
        .into_iter()
        .map(|folder| folder.path)
        .collect::<Vec<_>>(),
        vec![remote_project]
    );
    let marker_folder = fixture.root.path().join("second-event-marker");
    fs::create_dir(&marker_folder)?;
    let marker_uri = Target::remote_uri("loop", &marker_folder.to_string_lossy());
    bounded("remote event marker", router.nix_clear(marker_uri.clone())).await?;
    bounded("remote event marker delivery", async {
        loop {
            match workspace
                .events
                .recv()
                .await
                .expect("desktop event sink closed")
            {
                DesktopEvent::Host(HostEvent::ProjectsChanged(paths)) => {
                    panic!("daemon projects leaked into desktop sink: {paths:?}")
                }
                DesktopEvent::Host(HostEvent::NixChanged(path)) if path == marker_uri => break,
                _ => {}
            }
        }
    })
    .await;
    assert_eq!(
        paths(bounded("desktop projects_list", router.projects_list()).await?),
        vec![local_uri.clone()],
        "daemon's catalog must not overwrite desktop's list"
    );
    assert_eq!(
        bounded("project_remove", router.project_remove(local_uri)).await?,
        Vec::<SavedProject>::new()
    );
    match bounded("desktop project removal event", workspace.events.recv()).await {
        Some(DesktopEvent::Host(HostEvent::ProjectsChanged(paths))) => {
            assert!(paths.is_empty())
        }
        Some(_) => panic!("desktop project removal emitted wrong event"),
        None => panic!("desktop event sink closed"),
    }
    Ok(())
}
