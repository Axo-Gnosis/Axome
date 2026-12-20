//! Runs one test in a child copy of the test binary with a scratch HOME.
//! Shared by axome-server's unit and integration tests and, via `#[path]`, by src-tauri's.

use std::{fs, path::PathBuf, process::Command};

const TEST: &str = "AXOME_ISOLATED_TEST";
const MATCHED: &str = "AXOME_ISOLATED_MATCHED";

/// In the parent, reruns `test_path` (libtest `--exact` path) in a child and returns `None`.
/// In that child, returns `Some(scratch HOME)` so the caller runs the test body.
///
/// libtest exits 0 when `--exact` matches nothing, so the child writes a marker file
/// and the parent fails if it is missing: a renamed test cannot pass vacuously.
pub fn isolated(test_path: &str) -> Option<PathBuf> {
    if std::env::var(TEST).as_deref() == Ok(test_path) {
        fs::write(
            std::env::var_os(MATCHED).expect("isolated marker missing"),
            "",
        )
        .expect("write isolated marker");
        return Some(PathBuf::from(
            std::env::var_os("HOME").expect("isolated HOME missing"),
        ));
    }
    let root = tempfile::tempdir().expect("scratch root");
    let home = root.path().join("home");
    let git_config = root.path().join("gitconfig");
    let marker = root.path().join("matched");
    fs::create_dir(&home).expect("scratch home");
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
        .env(TEST, test_path)
        .env(MATCHED, &marker)
        .env("HOME", &home)
        .env("GIT_CONFIG_GLOBAL", &git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        // HostDirs prefers these over HOME; the client must not start a real service.
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env("AXOME_NO_AUTOSTART", "1")
        .status()
        .expect("launch isolated test");
    assert!(
        status.success(),
        "isolated test {test_path} failed: {status}"
    );
    assert!(marker.exists(), "isolated test {test_path} matched no test");
    None
}
