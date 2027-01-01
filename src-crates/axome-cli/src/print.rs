//! Non-interactive one-shot print mode (`-p` / piped stdin) with optional
//! structured JSONL streaming (`--json`).

use std::collections::HashSet;
use std::future::Future;
use std::io::{self, IsTerminal, Read, Write};

use anyhow::{anyhow, Context, Result};
use axome_protocol::{
    chat::{ChatBlock, ChatDelta, ChatEntryBody, ChatEvent, ChatPart, ChatRunOutcome, ChatState},
    share::ChatArtifactApproval,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::backend::Backend;
use crate::launch::LaunchOptions;

const PRINT_ARTIFACT_DECLINE_REASON: &str =
    "Non-interactive --print mode cannot approve artifact publishes.";

#[derive(Debug)]
struct ArtifactDeclineError(String);

impl std::fmt::Display for ArtifactDeclineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ArtifactDeclineError {}

pub struct PrintOptions {
    pub folder: String,
    pub prompt: String,
    pub launch: LaunchOptions,
    pub json: bool,
}

/// Reads prompt text from explicit CLI argument and/or piped stdin.
pub fn resolve_print_prompt(arg_prompt: Option<String>) -> Result<String> {
    let mut stdin_text = String::new();
    if !io::stdin().is_terminal() {
        io::stdin()
            .read_to_string(&mut stdin_text)
            .context("read prompt from stdin")?;
    }
    compose_prompt(arg_prompt, stdin_text)
}

fn compose_prompt(arg_prompt: Option<String>, stdin_text: String) -> Result<String> {
    match (arg_prompt, stdin_text.trim().is_empty()) {
        (Some(p), true) => Ok(p),
        (Some(mut prompt), false) => {
            prompt.push_str("\n\n");
            prompt.push_str(&stdin_text);
            Ok(prompt)
        }
        (None, false) => Ok(stdin_text),
        (None, true) => Err(anyhow!(
            "no prompt provided (pass -p <prompt> or pipe stdin)"
        )),
    }
}

pub async fn run_print(backend: &Backend, opts: PrintOptions) -> Result<()> {
    let chats = if opts.launch.reads_list() {
        let mut notices = backend.subscribe_host_events().await?;
        crate::launch::settled_chats(backend, &opts.folder, &mut notices).await?
    } else {
        Vec::new()
    };
    if let Some(id) = &opts.launch.resume {
        backend.resume(&opts.folder, id).await?;
    }
    let session_id = match opts.launch.target(&chats, &opts.folder) {
        Some(id) => id,
        None => {
            let catalog = backend
                .in_folder(&opts.folder, async |c, folder| c.chat_models(folder).await)
                .await?;
            opts.launch.create(backend, &opts.folder, &catalog).await?
        }
    };

    let (snapshot, mut sub) = backend
        .chat_attach(opts.folder.clone(), session_id.clone())
        .await?;

    let mut output = PrintOutput::start(io::stdout(), io::stderr(), opts.json, snapshot)?;

    // Register before submission so an interrupt during the prompt RPC is not lost.
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    opts.launch
        .setup(
            backend,
            &opts.folder,
            &session_id,
            vec![ChatPart::Text { text: opts.prompt }],
            true,
        )
        .await?;

    let (error, best_effort_abort) = tokio::select! {
        _ = interrupt.recv() => (anyhow!("interrupted"), false),
        result = output.stream(&mut sub.events, |call_id| {
            let folder = opts.folder.clone();
            let session_id = session_id.clone();
            async move {
                backend
                    .in_folder(&folder, async |c, folder| {
                        c.chat_artifact_decline(
                            folder,
                            session_id,
                            call_id,
                            Some(PRINT_ARTIFACT_DECLINE_REASON.into()),
                        )
                        .await
                    })
                    .await
                    .map_err(anyhow::Error::from)
            }
        }) => match result {
            Ok(()) => return Ok(()),
            Err(error) if error.is::<io::Error>() => (error, false),
            Err(error) if error.is::<ArtifactDeclineError>() => (error, true),
            Err(error) => return Err(error),
        },
    };
    let abort = backend
        .in_folder(&opts.folder, async |c, folder| {
            c.chat_abort(folder, session_id).await
        })
        .await;
    if !best_effort_abort {
        abort.context("could not stop the interrupted turn")?;
    }
    Err(error)
}

struct PrintOutput<W, E> {
    stdout: W,
    stderr: E,
    json: bool,
    streamed_any_text: bool,
    saw_running: bool,
    initial_artifact_approvals: Vec<ChatArtifactApproval>,
    declined_artifacts: HashSet<String>,
}

impl<W: Write, E: Write> PrintOutput<W, E> {
    fn start(stdout: W, stderr: E, json: bool, snapshot: Box<ChatState>) -> Result<Self> {
        let mut output = Self {
            stdout,
            stderr,
            json,
            streamed_any_text: false,
            saw_running: false,
            initial_artifact_approvals: snapshot.live.artifact_approvals.clone(),
            declined_artifacts: HashSet::new(),
        };
        if json {
            emit_json(&mut output.stdout, &ChatEvent::Snapshot { state: snapshot })?;
        }
        Ok(output)
    }

    async fn decline_pending_artifacts<F, Fut>(
        &mut self,
        approvals: &[ChatArtifactApproval],
        decline: &mut F,
    ) -> Result<()>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        for approval in approvals {
            if !self.declined_artifacts.insert(approval.call_id.clone()) {
                continue;
            }
            decline(approval.call_id.clone()).await.map_err(|err| {
                ArtifactDeclineError(format!(
                    "failed to decline artifact publish '{}' ({}): {err}",
                    approval.title, approval.call_id
                ))
            })?;
            if self.json {
                let notice = serde_json::json!({
                    "type": "artifactApprovalDeclined",
                    "callId": approval.call_id,
                    "title": approval.title,
                    "reason": PRINT_ARTIFACT_DECLINE_REASON,
                });
                let _ = emit_json(&mut self.stderr, &notice);
            } else {
                let _ = writeln!(
                    self.stderr,
                    "[artifact] declined publish \"{}\" ({}): {PRINT_ARTIFACT_DECLINE_REASON}",
                    approval.title, approval.call_id
                );
                let _ = self.stderr.flush();
            }
        }
        Ok(())
    }

    async fn stream<F, Fut>(
        &mut self,
        events: &mut UnboundedReceiver<ChatEvent>,
        mut decline_artifact: F,
    ) -> Result<()>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let mut awaiting_review = false;
        let mut failed_msg = None;

        let initial = std::mem::take(&mut self.initial_artifact_approvals);
        self.decline_pending_artifacts(&initial, &mut decline_artifact)
            .await?;

        let failure = loop {
            let Some(ev) = events.recv().await else {
                break Some(failed_msg.unwrap_or_else(|| {
                    "chat event stream ended before the turn completed".into()
                }));
            };
            if self.json {
                emit_json(&mut self.stdout, &ev)?;
            }
            match ev {
                ChatEvent::Delta {
                    delta: ChatDelta::Text { text, .. },
                } => {
                    if !self.json {
                        self.stdout.write_all(text.as_bytes())?;
                        self.stdout.flush()?;
                    }
                    self.streamed_any_text = true;
                }
                ChatEvent::Delta {
                    delta:
                        ChatDelta::ToolCall {
                            name,
                            partial: false,
                            ..
                        },
                } => {
                    if !self.json {
                        let _ = writeln!(self.stderr, "[tool] {name}");
                    }
                }
                ChatEvent::Entry { entry } => match entry.body {
                    ChatEntryBody::Assistant { blocks, error, .. } => {
                        if !self.json && !self.streamed_any_text {
                            for b in blocks {
                                if let ChatBlock::Text { text } = b {
                                    self.stdout.write_all(text.as_bytes())?;
                                }
                            }
                            self.stdout.flush()?;
                        }
                        self.streamed_any_text = false;
                        if let Some(err) = error {
                            failed_msg = Some(err);
                        }
                    }
                    ChatEntryBody::RunEnd { outcome, reason } => {
                        break if matches!(outcome, ChatRunOutcome::Failed) {
                            Some(reason.unwrap_or_else(|| "turn failed".into()))
                        } else if awaiting_review {
                            // A reviewed mode's `yield` ends the turn; nothing is saved yet.
                            Some(failed_msg.unwrap_or_else(|| {
                                "the turn ended with a result awaiting review; open the session to accept it".into()
                            }))
                        } else {
                            failed_msg
                        };
                    }
                    _ => {}
                },
                ChatEvent::Snapshot { state } => {
                    self.decline_pending_artifacts(
                        &state.live.artifact_approvals,
                        &mut decline_artifact,
                    )
                    .await?;
                }
                ChatEvent::Live { live } => {
                    awaiting_review = !live.reviews.is_empty();
                    self.decline_pending_artifacts(&live.artifact_approvals, &mut decline_artifact)
                        .await?;
                    if live.running {
                        self.saw_running = true;
                    } else if self.saw_running
                        && live.questions.is_empty()
                        && live.reviews.is_empty()
                        && live.artifact_approvals.is_empty()
                    {
                        break failed_msg;
                    }
                }
                ChatEvent::Error { message } | ChatEvent::Closed { message, .. } => {
                    break Some(message);
                }
                _ => {}
            }
        };

        if !self.json {
            writeln!(self.stdout)?;
            self.stdout.flush()?;
        }

        if let Some(err) = failure {
            return Err(anyhow!("{err}"));
        }
        Ok(())
    }
}

fn emit_json<T: serde::Serialize>(out: &mut impl Write, value: &T) -> Result<()> {
    serde_json::to_writer(&mut *out, value).map_err(io::Error::from)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_chat;
    use axome_protocol::chat::{ChatEntry, ChatReview, ChatServiceTier, ChatStopReason, ChatUsage};

    fn queued_events(events: impl IntoIterator<Item = ChatEvent>) -> UnboundedReceiver<ChatEvent> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        for event in events {
            tx.send(event).unwrap();
        }
        rx
    }

    fn text_delta(text: &str) -> ChatEvent {
        ChatEvent::Delta {
            delta: ChatDelta::Text {
                index: 0,
                text: text.into(),
            },
        }
    }

    fn tool_delta(partial: bool) -> ChatEvent {
        ChatEvent::Delta {
            delta: ChatDelta::ToolCall {
                index: 1,
                id: "tool-1".into(),
                name: "read".into(),
                arguments: None,
                partial,
            },
        }
    }

    fn entry(id: &str, body: ChatEntryBody) -> ChatEvent {
        ChatEvent::Entry {
            entry: ChatEntry {
                id: id.into(),
                timestamp: "2026-01-01T00:00:00Z".into(),
                body,
            },
        }
    }

    fn assistant(id: &str, text: &str, stop_reason: ChatStopReason) -> ChatEvent {
        entry(
            id,
            ChatEntryBody::Assistant {
                blocks: vec![ChatBlock::Text { text: text.into() }],
                model: "provider/model".into(),
                service_tier: ChatServiceTier::default(),
                thinking: None,
                usage: ChatUsage {
                    input: 3,
                    output: 1,
                    cache_read: 0,
                    cache_write: 0,
                    total_tokens: 4,
                    cost: None,
                    cost_billed: false,
                },
                stop_reason,
                error: None,
                failure: None,
                duration_ms: None,
                setup: None,
            },
        )
    }

    #[test]
    fn combines_prompt_and_nonblank_stdin_without_trimming() {
        assert_eq!(
            compose_prompt(Some("prefix".into()), "hello\n".into()).unwrap(),
            "prefix\n\nhello\n"
        );
        assert_eq!(
            compose_prompt(Some("prefix".into()), " \n\t".into()).unwrap(),
            "prefix"
        );
        assert_eq!(compose_prompt(None, " piped\n".into()).unwrap(), " piped\n");
        assert!(compose_prompt(None, " \n".into())
            .unwrap_err()
            .to_string()
            .contains("no prompt provided"));
    }

    async fn noop_decline(_: String) -> Result<()> {
        Ok(())
    }

    #[tokio::test]
    async fn json_lines_start_with_one_snapshot_and_keep_later_events_structured() {
        let snapshot = Box::new(test_chat());
        let later = [
            tool_delta(false),
            text_delta("answer\nwith a newline"),
            entry(
                "run-end",
                ChatEntryBody::RunEnd {
                    outcome: ChatRunOutcome::Done,
                    reason: None,
                },
            ),
        ];
        let mut events = queued_events(later.clone());
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        PrintOutput::start(&mut stdout, &mut stderr, true, snapshot.clone())
            .unwrap()
            .stream(&mut events, noop_decline)
            .await
            .unwrap();

        assert!(stderr.is_empty());
        assert_eq!(stdout.last(), Some(&b'\n'));
        let lines: Vec<ChatEvent> = std::str::from_utf8(&stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let expected: Vec<_> = std::iter::once(ChatEvent::Snapshot { state: snapshot })
            .chain(later)
            .collect();
        assert_eq!(lines, expected);
    }

    #[tokio::test]
    async fn plain_stream_avoids_duplicate_text_and_keeps_tools_on_stderr() {
        let snapshot = Box::new(test_chat());
        let mut running = snapshot.live.clone();
        running.running = true;
        let mut idle = running.clone();
        idle.running = false;
        let mut events = queued_events([
            ChatEvent::Live {
                live: Box::new(running),
            },
            text_delta("hello"),
            tool_delta(true),
            tool_delta(false),
            assistant("first", "hello", ChatStopReason::ToolUse),
            assistant("second", " world", ChatStopReason::Stop),
            ChatEvent::Live {
                live: Box::new(idle),
            },
        ]);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        PrintOutput::start(&mut stdout, &mut stderr, false, snapshot)
            .unwrap()
            .stream(&mut events, noop_decline)
            .await
            .unwrap();

        assert_eq!(stdout, b"hello world\n");
        assert_eq!(stderr, b"[tool] read\n");
    }

    #[tokio::test]
    async fn broken_stdout_reaches_turn_cancellation_in_both_formats() {
        for json in [false, true] {
            let (writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
            drop(reader);
            // The turn has already started; break the pipe on the first delta.
            let mut output =
                PrintOutput::start(writer, io::sink(), false, Box::new(test_chat())).unwrap();
            output.json = json;
            let mut events = queued_events([text_delta("answer")]);
            let error = output.stream(&mut events, noop_decline).await.unwrap_err();
            assert_eq!(
                error.downcast::<io::Error>().unwrap().kind(),
                io::ErrorKind::BrokenPipe
            );
        }
    }

    #[tokio::test]
    async fn run_end_with_a_pending_review_is_not_success() {
        let snapshot = Box::new(test_chat());
        let mut running = snapshot.live.clone();
        running.running = true;
        let mut reviewing = running.clone();
        reviewing.running = false;
        reviewing.reviews.push(ChatReview {
            call_id: "review-1".into(),
            mode: "plan".into(),
            result: serde_json::json!({ "title": "Draft", "file": "local://plan.md" }),
            plan: true,
        });
        let mut events = queued_events([
            ChatEvent::Live {
                live: Box::new(running),
            },
            text_delta("partial answer"),
            ChatEvent::Live {
                live: Box::new(reviewing),
            },
            entry(
                "run-end",
                ChatEntryBody::RunEnd {
                    outcome: ChatRunOutcome::Done,
                    reason: None,
                },
            ),
        ]);
        let mut stdout = Vec::new();
        let error = PrintOutput::start(&mut stdout, io::sink(), false, snapshot)
            .unwrap()
            .stream(&mut events, noop_decline)
            .await
            .unwrap_err();

        assert_eq!(stdout, b"partial answer\n");
        assert_eq!(
            error.to_string(),
            "the turn ended with a result awaiting review; open the session to accept it"
        );
    }

    #[tokio::test]
    async fn closed_reports_its_message_without_waiting_for_eof() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(ChatEvent::Closed {
            message: "session was deleted".into(),
            missing: true,
        })
        .unwrap();
        // A real subscription retains its sender until detached.
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            PrintOutput::start(io::sink(), io::sink(), true, Box::new(test_chat()))
                .unwrap()
                .stream(&mut rx, noop_decline),
        )
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().to_string(), "session was deleted");
    }

    #[tokio::test]
    async fn backend_switch_and_pre_run_idle_live_do_not_end_print_stream_early() {
        use axome_protocol::chat::{ChatBackend, ChatCapabilities, ChatCompactionReason};

        for json in [false, true] {
            let snapshot = Box::new(test_chat());
            let mut idle = snapshot.live.clone();
            idle.running = false;
            let mut running = idle.clone();
            running.running = true;

            let switch_events = [
                entry(
                    "c1",
                    ChatEntryBody::Compaction {
                        summary: "switched context".into(),
                        tokens_before: 1200,
                        reason: Some(ChatCompactionReason::BackendSwitch),
                    },
                ),
                entry(
                    "bc1",
                    ChatEntryBody::BackendChange {
                        from: ChatBackend::Native,
                        to: ChatBackend::Driver {
                            driver: "agy".into(),
                        },
                        seeded: true,
                    },
                ),
                ChatEvent::BackendChanged {
                    backend: ChatBackend::Driver {
                        driver: "agy".into(),
                    },
                    capabilities: ChatCapabilities::default(),
                },
                ChatEvent::Live {
                    live: Box::new(idle.clone()),
                },
                ChatEvent::Live {
                    live: Box::new(running),
                },
                text_delta("after switch"),
                assistant("a1", "after switch", ChatStopReason::Stop),
                ChatEvent::Live {
                    live: Box::new(idle),
                },
            ];

            let mut events = queued_events(switch_events.clone());
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            PrintOutput::start(&mut stdout, &mut stderr, json, snapshot.clone())
                .unwrap()
                .stream(&mut events, noop_decline)
                .await
                .unwrap();

            assert!(stderr.is_empty());
            if json {
                let lines: Vec<ChatEvent> = std::str::from_utf8(&stdout)
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
                let expected: Vec<_> = std::iter::once(ChatEvent::Snapshot { state: snapshot })
                    .chain(switch_events)
                    .collect();
                assert_eq!(lines, expected);
            } else {
                assert_eq!(stdout, b"after switch\n");
            }
        }
    }

    #[tokio::test]
    async fn print_mode_declines_pending_artifact_approvals_once_and_fails_closed() {
        let approval = crate::state::test_artifact_approval;

        for json in [false, true] {
            let mut snapshot = Box::new(test_chat());
            snapshot.live.artifact_approvals = vec![approval("pub-init")];
            let mut running = snapshot.live.clone();
            running.running = true;
            running.artifact_approvals = vec![approval("pub-init"), approval("pub-live")];
            let mut repeated = running.clone();
            repeated.artifact_approvals = vec![approval("pub-live")];
            let mut done = repeated.clone();
            done.running = false;
            done.artifact_approvals.clear();

            let mut events = queued_events([
                ChatEvent::Live {
                    live: Box::new(running),
                },
                ChatEvent::Live {
                    live: Box::new(repeated),
                },
                text_delta("declined"),
                ChatEvent::Live {
                    live: Box::new(done),
                },
            ]);
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut declined = Vec::new();
            PrintOutput::start(&mut stdout, &mut stderr, json, snapshot)
                .unwrap()
                .stream(&mut events, |call_id| {
                    declined.push(call_id);
                    async { Ok(()) }
                })
                .await
                .unwrap();

            assert_eq!(declined, vec!["pub-init", "pub-live"]);
            let err_text = String::from_utf8(stderr).unwrap();
            if json {
                let notices: Vec<serde_json::Value> = err_text
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect();
                assert_eq!(notices.len(), 2);
                assert_eq!(notices[0]["type"], "artifactApprovalDeclined");
                assert_eq!(notices[0]["callId"], "pub-init");
                assert_eq!(notices[1]["callId"], "pub-live");
                // Stdout remains strictly valid ChatEvent JSONL.
                for line in std::str::from_utf8(&stdout).unwrap().lines() {
                    serde_json::from_str::<ChatEvent>(line).unwrap();
                }
            } else {
                assert!(err_text.contains("pub-init"));
                assert!(err_text.contains("pub-live"));
                assert!(err_text.contains(PRINT_ARTIFACT_DECLINE_REASON));
            }
        }

        // If the decline RPC fails, --print fails immediately instead of hanging.
        let mut snapshot = Box::new(test_chat());
        snapshot.live.artifact_approvals = vec![approval("pub-err")];
        let (_tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let err = PrintOutput::start(io::sink(), io::sink(), false, snapshot)
            .unwrap()
            .stream(&mut rx, |_| async { Err(anyhow!("rpc down")) })
            .await
            .unwrap_err();
        assert!(err.is::<ArtifactDeclineError>());
        assert!(err
            .to_string()
            .contains("failed to decline artifact publish"));
        assert!(err.to_string().contains("rpc down"));
    }
}
