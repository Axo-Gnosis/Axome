use std::{fs, process::Command};

pub fn isolated(test_path: &str) -> bool {
    const MARKER: &str = "AXOME_ISOLATED_TEST";
    if std::env::var(MARKER).as_deref() == Ok(test_path) {
        return true;
    }
    let home = tempfile::tempdir().expect("scratch home");
    let git_config = home.path().join("gitconfig");
    fs::write(&git_config, "").expect("scratch git config");
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    // Ambient provider keys make model catalogs differ from CI's empty one.
    // ponytail: `*_API_KEY` covers env-keyed providers; clear the env wholesale if other credentials leak in.
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().ends_with("_API_KEY") {
            command.env_remove(key);
        }
    }
    let status = command
        .args(["--exact", test_path, "--nocapture"])
        .env(MARKER, test_path)
        .env("HOME", home.path())
        .env("GIT_CONFIG_GLOBAL", git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("launch isolated test");
    assert!(
        status.success(),
        "isolated test {test_path} failed: {status}"
    );
    false
}
