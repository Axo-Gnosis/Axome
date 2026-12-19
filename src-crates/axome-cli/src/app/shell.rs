//! Inline `!cmd` / `!!cmd` local shell runner inside the project's resolved
//! login + Nix environment, streaming output live into `AppState::shell_runs`.

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Instant;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::state::LocalShellRun;

use super::App;

const MAX_CAPTURED_BYTES: usize = 128 * 1024;
const READ_BYTES: usize = 4096;
/// Chunks in flight to the UI; the capture budget already caps total bytes.
const QUEUED_CHUNKS: usize = 16;

/// Output and status of the one active run; `ActiveShell` knows which row.
pub(super) enum ShellEvent {
    Output(String),
    Done {
        exit_code: Option<i32>,
        duration_ms: u64,
        aborted: bool,
    },
}

pub(super) struct ActiveShell {
    run_idx: usize,
    rx: mpsc::Receiver<ShellEvent>,
    abort_tx: Option<oneshot::Sender<()>>,
}

/// Shared stdout+stderr capture limit, applied before queueing. Each read is
/// decoded lossily on its own and cut at a char boundary, so a multibyte char
/// that does not fit leaves room a later ASCII read can still use.
struct CaptureBudget {
    remaining: usize,
}

impl CaptureBudget {
    fn take(&mut self, bytes: &[u8]) -> Option<String> {
        if self.remaining == 0 {
            return None;
        }
        let chunk = String::from_utf8_lossy(bytes);
        let take = chunk.floor_char_boundary(self.remaining.min(chunk.len()));
        if take == 0 {
            return None;
        }
        self.remaining -= take;
        Some(chunk[..take].to_owned())
    }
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
        let env = match self.backend.folder_env(self.state.folder.clone()).await {
            Ok(env) => env,
            Err(error) => {
                self.state
                    .set_toast(format!("Could not load shell environment: {error}"), true);
                return;
            }
        };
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

        let (tx, rx) = mpsc::channel(QUEUED_CHUNKS);
        let (abort_tx, abort_rx) = oneshot::channel();
        self.active_shell = Some(ActiveShell {
            run_idx,
            rx,
            abort_tx: Some(abort_tx),
        });

        tokio::spawn(run_shell_task(folder, command, env, tx, abort_rx));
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
        let Some(run_idx) = self.active_shell.as_ref().map(|s| s.run_idx) else {
            return;
        };
        match ev {
            ShellEvent::Output(chunk) => {
                // Branch resets clear rows while the process keeps running.
                if let Some(run) = self.state.shell_runs.get_mut(run_idx) {
                    run.output.push_str(&chunk);
                }
            }
            ShellEvent::Done {
                exit_code,
                duration_ms,
                aborted,
            } => {
                self.active_shell = None;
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
                    self.composer.insert_paste(&payload);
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
    folder: String,
    command: String,
    env: HashMap<String, String>,
    tx: mpsc::Sender<ShellEvent>,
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
            let _ = tx
                .send(ShellEvent::Output(format!(
                    "Failed to spawn {shell}: {err}\n"
                )))
                .await;
            let _ = tx
                .send(ShellEvent::Done {
                    exit_code: Some(127),
                    duration_ms: started.elapsed().as_millis() as u64,
                    aborted: false,
                })
                .await;
            return;
        }
    };

    let drain = drain_output(child.stdout.take(), child.stderr.take(), &tx);
    // Runs beside the drain so a full queue cannot delay noticing Esc.
    let status = async {
        tokio::select! {
            status = child.wait() => (status.ok().and_then(|s| s.code()), false),
            _ = &mut abort_rx => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                (None, true)
            }
        }
    };
    let ((), (exit_code, aborted)) = tokio::join!(drain, status);

    let _ = tx
        .send(ShellEvent::Done {
            exit_code,
            duration_ms: started.elapsed().as_millis() as u64,
            aborted,
        })
        .await;
}

/// Reads both pipes until EOF, queueing output within the capture budget and
/// discarding the rest. Stops early, closing the pipes, if the UI went away.
async fn drain_output(
    mut stdout: Option<impl AsyncRead + Unpin>,
    mut stderr: Option<impl AsyncRead + Unpin>,
    tx: &mpsc::Sender<ShellEvent>,
) {
    let mut budget = CaptureBudget {
        remaining: MAX_CAPTURED_BYTES,
    };
    let (mut out_buf, mut err_buf) = ([0u8; READ_BYTES], [0u8; READ_BYTES]);
    while stdout.is_some() || stderr.is_some() {
        let (from_stdout, n) = tokio::select! {
            n = read_pipe(stdout.as_mut(), &mut out_buf) => (true, n),
            n = read_pipe(stderr.as_mut(), &mut err_buf) => (false, n),
        };
        let bytes = if from_stdout {
            &out_buf[..n]
        } else {
            &err_buf[..n]
        };
        if n == 0 {
            if from_stdout {
                stdout = None;
            } else {
                stderr = None;
            }
        } else if let Some(chunk) = budget.take(bytes) {
            if tx.send(ShellEvent::Output(chunk)).await.is_err() {
                return;
            }
        }
    }
}

/// One read; 0 on EOF or error, never resolves for a closed pipe.
async fn read_pipe(pipe: Option<&mut (impl AsyncRead + Unpin)>, buf: &mut [u8]) -> usize {
    match pipe {
        Some(pipe) => pipe.read(buf).await.unwrap_or(0),
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_budget_skips_multibyte_that_does_not_fit_but_keeps_later_ascii() {
        let mut budget = CaptureBudget {
            remaining: MAX_CAPTURED_BYTES,
        };
        let head = "a".repeat(MAX_CAPTURED_BYTES - 2);
        assert_eq!(budget.take(head.as_bytes()).as_deref(), Some(head.as_str()));
        // "€" is 3 bytes: nothing of it fits in the last 2.
        assert_eq!(budget.take("€".as_bytes()), None);
        // The unused bytes still take a later ASCII read, cut to the cap.
        assert_eq!(budget.take(b"xyz").as_deref(), Some("xy"));
        assert_eq!(budget.take(b"w"), None);
    }
}
