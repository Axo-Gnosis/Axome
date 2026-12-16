use anyhow::{ensure, Result};
use serde_json::json;
use std::{fs, path::Path, process::Command};

pub const SESSION_ID: &str = "01950300-0000-7000-8000-000000000001";

pub fn add_linked_worktree(repo: &Path, linked: &Path) -> Result<()> {
    let git = |args: &[&str]| -> Result<()> {
        let output = Command::new("git").current_dir(repo).args(args).output()?;
        ensure!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    git(&["add", "hello.txt"])?;
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "commit",
        "--quiet",
        "-m",
        "initial",
    ])?;
    git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        linked.to_str().unwrap(),
        "HEAD",
    ])
}

/// Selector of the offline model `write_test_models` declares.
#[allow(
    dead_code,
    reason = "src-tauri's suite includes this module but never selects it"
)]
pub const TEST_MODEL: &str = "test/m";

/// Declare one unreachable model so chat tests never depend on ambient
/// provider credentials; nothing here ever prompts it.
pub fn write_test_models(config: &Path) -> Result<()> {
    fs::write(
        config.join("models.jsonc"),
        json!({"providers": {"test": {
            "api": "openai-completions",
            "baseUrl": "http://127.0.0.1:9/v1",
            "models": [{"id": "m", "input": ["text"]}]
        }}})
        .to_string(),
    )?;
    Ok(())
}

/// Start each host with its own copy of the saved ID. The tests open real live
/// sessions from these records; ChatCreate would generate different IDs.
pub fn seed_chat(config: &Path, data: &Path, folder: &Path) -> Result<()> {
    fs::create_dir_all(config)?;
    write_test_models(config)?;
    let folder = fs::canonicalize(folder)?;
    let encoded = folder
        .to_str()
        .unwrap()
        .trim_start_matches('/')
        .replace(['/', '\\', ':'], "-");
    let store = data.join("axo/sessions").join(format!("--{encoded}--"));
    fs::create_dir_all(&store)?;
    let timestamp = "2026-01-01T00:00:00Z";
    let header = json!({"type": "session", "version": 1, "id": SESSION_ID, "timestamp": timestamp, "cwd": folder});
    let model = json!({"type": "model_change", "id": "00000001", "timestamp": timestamp, "provider": "test", "modelId": "m"});
    fs::write(
        store.join(format!("{SESSION_ID}.jsonl")),
        format!("{header}\n{model}\n"),
    )?;
    Ok(())
}
