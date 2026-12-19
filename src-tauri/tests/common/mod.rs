use axome_protocol::local::HostDirs;
use axome_server::{serve, ServeOptions, ServerHandle};
use std::{fs, path::Path, process::Command};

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
        desktop_command: None,
        web_assets_dir: None,
        bun: None,
        web_heartbeat: Default::default(),
    })
    .await
}
