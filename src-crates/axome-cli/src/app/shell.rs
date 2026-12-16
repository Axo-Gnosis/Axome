//! Inline `!cmd` / `!!cmd` local shell runner inside the project's resolved
//! login + Nix environment, streaming output live into `AppState::shell_runs`.

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Instant;

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::state::LocalShellRun;

use super::App;

const MAX_CAPTURED_BYTES: usize = 128 * 1024;

pub(super) enum ShellEvent {
    Output {
        run_idx: usize,
        chunk: String,
    },
    Done {
        run_idx: usize,
        exit_code: Option<i32>,
        duration_ms: u64,
        aborted: bool,
    },
}

pub(super) struct ActiveShell {
    pub(super) run_idx: usize,
    pub(super) rx: mpsc::UnboundedReceiver<ShellEvent>,
    pub(super) abort_tx: Option<oneshot::Sender<()>>,
}

pub(super) async fn recv_shell(active: &mut Option<ActiveShell>) -> Option<ShellEvent> {
    let Some(shell) = active.as_mut() else {
        return std::future::pending().await;
    };
    shell.rx.recv().await
}

impl App<'_> {
    pub(super) async fn start_local_shell(&mut self, command: String, attach: bool) {
        if self.active_shell.is_some() {
            self.state.set_toast(
                "A local shell command is already running (Esc to stop).",
                true,
            );
            return;
        }
        let env = self
            .backend
            .folder_env(self.state.folder.clone())
            .await
            .unwrap_or_else(|_| std::env::vars().collect());
        let folder = self.state.folder.clone();
        let run_idx = self.state.shell_runs.len();
        self.state.shell_runs.push(LocalShellRun {
            command: command.clone(),
            attach,
            output: String::new(),
            exit_code: None,
            running: true,
            collapsed: false,
            duration_ms: 0,
        });
        self.state.scroll.scroll_to_bottom();

        let (tx, rx) = mpsc::unbounded_channel();
        let (abort_tx, abort_rx) = oneshot::channel();
        self.active_shell = Some(ActiveShell {
            run_idx,
            rx,
            abort_tx: Some(abort_tx),
        });

        tokio::spawn(run_shell_task(run_idx, folder, command, env, tx, abort_rx));
    }

    pub(super) fn abort_local_shell(&mut self) -> bool {
        let Some(shell) = self.active_shell.as_mut() else {
            return false;
        };
        if let Some(tx) = shell.abort_tx.take() {
            let _ = tx.send(());
            self.state.set_toast("Stopping local shell command…", false);
            return true;
        }
        false
    }

    pub(super) fn handle_shell_event(&mut self, ev: ShellEvent) {
        match ev {
            ShellEvent::Output { run_idx, chunk } => {
                if let Some(run) = self.state.shell_runs.get_mut(run_idx) {
                    if run.output.len() < MAX_CAPTURED_BYTES {
                        let remain = MAX_CAPTURED_BYTES - run.output.len();
                        let take = chunk.floor_char_boundary(remain.min(chunk.len()));
                        run.output.push_str(&chunk[..take]);
                    }
                }
            }
            ShellEvent::Done {
                run_idx,
                exit_code,
                duration_ms,
                aborted,
            } => {
                if self
                    .active_shell
                    .as_ref()
                    .is_some_and(|s| s.run_idx == run_idx)
                {
                    self.active_shell = None;
                }
                let attach_payload = self.state.shell_runs.get_mut(run_idx).and_then(|run| {
                    run.running = false;
                    run.exit_code = exit_code;
                    run.duration_ms = duration_ms;
                    let non_empty = run.output.lines().filter(|l| !l.trim().is_empty()).count();
                    run.collapsed = non_empty == 0;
                    if run.attach && !aborted {
                        let status = exit_code.map_or_else(|| "?".to_owned(), |c| c.to_string());
                        let body = run.output.trim_end();
                        let block = if body.is_empty() {
                            format!("$ {}  (exit {status})\n", run.command)
                        } else {
                            format!("$ {}  (exit {status})\n{body}\n", run.command)
                        };
                        Some(block)
                    } else {
                        None
                    }
                });
                if let Some(payload) = attach_payload {
                    let wrap = self.composer_wrap_width();
                    self.composer.insert_paste(&payload, wrap);
                    self.state
                        .set_toast("Attached shell output to draft.", false);
                } else if aborted {
                    self.state.set_toast("Local shell command stopped.", false);
                }
            }
        }
    }
}

async fn run_shell_task(
    run_idx: usize,
    folder: String,
    command: String,
    env: HashMap<String, String>,
    tx: mpsc::UnboundedSender<ShellEvent>,
    mut abort_rx: oneshot::Receiver<()>,
) {
    let started = Instant::now();
    let shell = env
        .get("SHELL")
        .filter(|s| !s.trim().is_empty())
        .map(String::as_str)
        .unwrap_or("/bin/sh");

    let mut cmd = Command::new(shell);
    cmd.arg("-c")
        .arg(&command)
        .current_dir(&folder)
        .env_clear()
        .envs(&env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            let _ = tx.send(ShellEvent::Output {
                run_idx,
                chunk: format!("Failed to spawn {shell}: {err}\n"),
            });
            let _ = tx.send(ShellEvent::Done {
                run_idx,
                exit_code: Some(127),
                duration_ms: started.elapsed().as_millis() as u64,
                aborted: false,
            });
            return;
        }
    };

    let mut readers = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        let tx_out = tx.clone();
        readers.push(tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                if tx_out.send(ShellEvent::Output { run_idx, chunk }).is_err() {
                    break;
                }
            }
        }));
    }
    if let Some(mut stderr) = child.stderr.take() {
        let tx_err = tx.clone();
        readers.push(tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                if tx_err.send(ShellEvent::Output { run_idx, chunk }).is_err() {
                    break;
                }
            }
        }));
    }

    let (exit_code, aborted) = tokio::select! {
        status = child.wait() => {
            (status.ok().and_then(|s| s.code()), false)
        }
        _ = &mut abort_rx => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            (None, true)
        }
    };

    for reader in readers {
        let _ = reader.await;
    }

    let _ = tx.send(ShellEvent::Done {
        run_idx,
        exit_code,
        duration_ms: started.elapsed().as_millis() as u64,
        aborted,
    });
}
