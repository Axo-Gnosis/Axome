//! Non-interactive one-shot print mode (`-p` / piped stdin) with optional
//! structured JSONL streaming (`--json`).

use std::collections::{HashSet, VecDeque};
use std::io::{self, IsTerminal, Read, Write};

use anyhow::{anyhow, Context, Result};
use axome_protocol::chat::{
    ChatBlock, ChatDelta, ChatEntryBody, ChatEvent, ChatPart, ChatRunOutcome, ChatState,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::backend::Backend;
use crate::launch::LaunchOptions;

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
    let mut session_id = session_id;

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

    // A prompt the server hands off to another backend is answered in the new session.
    let error = loop {
        let result = tokio::select! {
            _ = interrupt.recv() => break anyhow!("interrupted"),
            result = output.stream(&mut sub.events) => result,
        };
        let next = match result {
            Ok(StreamEnd::Done) => return Ok(()),
            Ok(StreamEnd::HandedOff(next)) => next,
            Err(error) if error.is::<io::Error>() => break error,
            Err(error) => return Err(error),
        };
        let (snapshot, next_sub) = backend
            .chat_attach(opts.folder.clone(), next.clone())
            .await?;
        output.follow(snapshot)?;
        (session_id, sub) = (next, next_sub);
    };
    backend
        .in_folder(&opts.folder, async |c, folder| {
            c.chat_abort(folder, session_id).await
        })
        .await
        .context("could not stop the interrupted turn")?;
    Err(error)
}

#[derive(Debug, PartialEq)]
enum StreamEnd {
    Done,
    /// The session handed the prompt off to this session id.
    HandedOff(String),
}

struct PrintOutput<W, E> {
    stdout: W,
    stderr: E,
    json: bool,
    streamed_any_text: bool,
    saw_running: bool,
    /// Entries of the snapshots so far; a handed-off session keeps the ids it copied.
    known: HashSet<String>,
    /// What a handed-off session did before it was attached, processed before live events.
    backlog: VecDeque<ChatEvent>,
}

impl<W: Write, E: Write> PrintOutput<W, E> {
    fn start(stdout: W, stderr: E, json: bool, snapshot: Box<ChatState>) -> Result<Self> {
        let mut output = Self {
            stdout,
            stderr,
            json,
            streamed_any_text: false,
            saw_running: false,
            known: entry_ids(&snapshot),
            backlog: VecDeque::new(),
        };
        if json {
            emit_json(&mut output.stdout, &ChatEvent::Snapshot { state: snapshot })?;
        }
        Ok(output)
    }

    /// Picks up a handed-off session, which may already be mid-answer or even done.
    fn follow(&mut self, snapshot: Box<ChatState>) -> Result<()> {
        self.saw_running = false;
        self.streamed_any_text = false;
        let known = std::mem::replace(&mut self.known, entry_ids(&snapshot));
        self.backlog.push_back(ChatEvent::Live {
            live: Box::new(snapshot.live.clone()),
        });
        for entry in &snapshot.entries {
            if !known.contains(&entry.id) {
                self.backlog.push_back(ChatEvent::Entry {
                    entry: entry.clone(),
                });
            }
        }
        for (index, block) in snapshot.streaming.iter().flatten().enumerate() {
            if let ChatBlock::Text { text } = block {
                self.backlog.push_back(ChatEvent::Delta {
                    delta: ChatDelta::Text {
                        index: index as _,
                        text: text.clone(),
                    },
                });
            }
        }
        if self.json {
            emit_json(&mut self.stdout, &ChatEvent::Snapshot { state: snapshot })?;
        }
        Ok(())
    }

    async fn stream(&mut self, events: &mut UnboundedReceiver<ChatEvent>) -> Result<StreamEnd> {
        let mut awaiting_review = false;
        let mut failed_msg = None;

        let failure = loop {
            let ev = if let Some(ev) = self.backlog.pop_front() {
                ev // Already in the emitted snapshot.
            } else {
                let Some(ev) = events.recv().await else {
                    break Some(failed_msg.unwrap_or_else(|| {
                        "chat event stream ended before the turn completed".into()
                    }));
                };
                if self.json {
                    emit_json(&mut self.stdout, &ev)?;
                }
                ev
            };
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
                ChatEvent::Live { live } => {
                    awaiting_review = !live.reviews.is_empty();
                    if live.running {
                        self.saw_running = true;
                    } else if self.saw_running
                        && live.questions.is_empty()
                        && live.reviews.is_empty()
                    {
                        break failed_msg;
                    }
                }
                ChatEvent::HandedOff { session_id, .. } => {
                    return Ok(StreamEnd::HandedOff(session_id));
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
        Ok(StreamEnd::Done)
    }
}

fn entry_ids(snapshot: &ChatState) -> HashSet<String> {
    snapshot
        .entries
        .iter()
        .map(|entry| entry.id.clone())
        .collect()
}

fn emit_json(stdout: &mut impl Write, ev: &ChatEvent) -> Result<()> {
    serde_json::to_writer(&mut *stdout, ev).map_err(io::Error::from)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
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
            .stream(&mut events)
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

    /// A script must not hang when the new session finished before it was attached.
    #[tokio::test]
    async fn a_handed_off_turn_that_already_finished_is_printed_once() {
        let of = |event| match event {
            ChatEvent::Entry { entry } => entry,
            _ => unreachable!(),
        };
        let run_end = |id: &str| {
            of(entry(
                id,
                ChatEntryBody::RunEnd {
                    outcome: ChatRunOutcome::Done,
                    reason: None,
                },
            ))
        };
        let mut old = Box::new(test_chat());
        old.entries = vec![
            of(assistant("a1", "old answer", ChatStopReason::Stop)),
            run_end("r1"),
        ];
        let mut next = old.clone();
        next.entries.extend([
            of(assistant("a2", "new answer", ChatStopReason::Stop)),
            run_end("r2"),
        ]);
        let (_open, mut events) = tokio::sync::mpsc::unbounded_channel();
        let mut stdout = Vec::new();
        let mut output = PrintOutput::start(&mut stdout, Vec::new(), false, old).unwrap();
        output.follow(next).unwrap();
        let end = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            output.stream(&mut events),
        )
        .await
        .expect("finished without live events")
        .unwrap();
        assert_eq!(end, StreamEnd::Done);
        drop(output);
        assert_eq!(String::from_utf8(stdout).unwrap(), "new answer\n");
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
            .stream(&mut events)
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
            let error = output.stream(&mut events).await.unwrap_err();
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
            .stream(&mut events)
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
                .stream(&mut rx),
        )
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().to_string(), "session was deleted");
    }
}
