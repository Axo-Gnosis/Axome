use axome_protocol::local::HostDirs;
use axome_server::{serve, ServeOptions, ServerHandle};
use std::{fs, path::Path, process::Command};

#[path = "../../../src-crates/axome-server/src/test_support.rs"]
mod test_support;
pub use test_support::isolated;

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
        listen: None,
        config_file: None,
        desktop_command: None,
        web_assets_dir: None,
        bun: None,
        web_heartbeat: Default::default(),
    })
    .await
}
