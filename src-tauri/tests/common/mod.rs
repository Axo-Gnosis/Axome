use anyhow::Context;
use axome_client::Identity;
use axome_lib::{host_events::DesktopEvent, router::WorkspaceRouter};
use axome_protocol::{errors::ApiError, local::HostDirs, rpc::HostEventWire};
use axome_server::{auth::append_authorized, serve, ServeOptions, ServerHandle};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};

#[path = "../pipe.rs"]
mod pipe;

// Each isolated test spawns its own subprocess so HOME/git remain isolated for its lifetime.
pub fn isolated_home(test_path: &str) -> Option<std::path::PathBuf> {
    const MARKER: &str = "AXOME_ISOLATED_TEST";
    if std::env::var(MARKER).as_deref() == Ok(test_path) {
        return Some(std::path::PathBuf::from(
            std::env::var_os("HOME").expect("isolated HOME missing"),
        ));
    }
    let root = tempfile::tempdir().expect("scratch home");
    let home = root.path().join("home");
    let git_config = root.path().join("gitconfig");
    fs::create_dir_all(&home).expect("create scratch home");
    fs::write(&git_config, "").expect("scratch git config");
    let status = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", test_path, "--nocapture"])
        .env(MARKER, test_path)
        .env("AXOME_NO_AUTOSTART", "1")
        .env("HOME", &home)
        .env("GIT_CONFIG_GLOBAL", &git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CACHE_HOME")
        .status()
        .expect("launch isolated test");
    assert!(
        status.success(),
        "isolated test {test_path} failed: {status}"
    );
    None
}

pub fn init_repo(path: &Path) -> anyhow::Result<()> {
    let git = Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init"])
        .arg(path)
        .output()?;
    anyhow::ensure!(
        git.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&git.stderr)
    );
    fs::write(path.join("hello.txt"), "sentinel\n")?;
    Ok(())
}

pub async fn start_service(dirs: &HostDirs) -> anyhow::Result<ServerHandle> {
    serve(ServeOptions {
        dirs: dirs.clone(),
        listen: Some("127.0.0.1:0".parse()?),
        config_file: None,
        web_assets_dir: None,
        bun: None,
        web_heartbeat: Default::default(),
    })
    .await
}

pub fn router(dirs: &HostDirs) -> (WorkspaceRouter, mpsc::UnboundedReceiver<DesktopEvent>) {
    let (send, events) = mpsc::unbounded_channel();
    let sink = Arc::new(move |event| send.send(event).map_err(|error| error.to_string()));
    (WorkspaceRouter::with_events(dirs.clone(), sink), events)
}

pub async fn probe_file_watch(
    events: &mut mpsc::UnboundedReceiver<DesktopEvent>,
    repository: &Path,
    folder: &str,
    dir: &str,
) -> anyhow::Result<()> {
    let probe = repository.join(dir).join("watch-probe.txt");
    // Watch registration and the daemon's event subscription run on separate
    // streams. Keep generating changes until both paths are ready.
    timeout(Duration::from_secs(5), async {
        let mut retry = tokio::time::interval(Duration::from_millis(400));
        loop {
            tokio::select! {
                _ = retry.tick() => fs::write(&probe, "changed\n")?,
                event = events.recv() => {
                    if let DesktopEvent::Service { server, event: HostEventWire::FilesChanged(event) } =
                        event.expect("host event channel closed")
                    {
                        if event.folder_path == folder && event.dirs.iter().any(|d| d == dir) {
                            assert_eq!(server.is_some(), folder.starts_with("axome://"));
                            return Ok(());
                        }
                    }
                }
            }
        }
    })
    .await
    .with_context(|| format!("timed out waiting for file watch on {}", probe.display()))?
}

pub async fn start_loop(root: &Path) -> anyhow::Result<(ServerHandle, Identity, Value)> {
    let dirs = HostDirs::under(&root.join("remote"));
    let server = start_service(&dirs).await?;
    let desktop_config = HostDirs::under(root).config;
    fs::create_dir_all(&desktop_config)?;
    let remotes = json!({
        "loop": {
            "address": format!("localhost:{}", server.local_addr.port()),
            "fingerprint": server.fingerprint.to_string(),
        }
    });
    fs::write(
        desktop_config.join("settings.jsonc"),
        serde_json::to_vec(&json!({ "remotes": remotes }))?,
    )?;
    let identity = Identity::load_or_generate(&desktop_config, "client")?;
    append_authorized(&dirs.config, identity.fingerprint(), "router-test")?;
    Ok((server, identity, remotes))
}

pub async fn close_shell(
    router: &WorkspaceRouter,
    run_id: &str,
    folder: &str,
) -> Result<(), ApiError> {
    router
        .terminal_action(
            folder.into(),
            run_id.into(),
            axome_protocol::pty::PtyKind::Shell { preset: None },
            axome_protocol::pty::TerminalAction::Close,
        )
        .await
}
