//! Axo journal summaries for the folder session index.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use axo::store::{Entry, RunOutcome};
use axo_agent::AgentMessage;
use axo_ai::{AssistantBlock, AssistantMessage, Message, UserBlock};
use axome_protocol::session::{ChatRunSummary, LastMessage, MessageRole, SettledOutcome};
use chrono::{DateTime, SecondsFormat, Utc};
use parking_lot::Mutex;

use super::convert;

/// One chat observed in a journal listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HistoryRow {
    pub id: String,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub last_message: Option<LastMessage>,
    pub last_run: Option<ChatRunSummary>,
    pub message_count: Option<u32>,
    pub updated_at: Option<String>,
    pub model: Option<String>,
}

impl HistoryRow {
    /// Counts one user/assistant record with conversation text and makes it the last
    /// message, reusing the preview's buffer. Blank and marker blocks drop out; a record
    /// with nothing left (tool-only, meta, markers) leaves the row untouched. Rows that
    /// read a whole conversation start at `message_count: Some(0)`.
    fn push_message<'a>(
        &mut self,
        role: MessageRole,
        texts: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        let fresh = self.last_message.is_none();
        let message = self.last_message.get_or_insert_with(|| LastMessage {
            role,
            text: String::new(),
        });
        // Append after the old preview and drain it only once new text arrived, so an
        // empty record keeps the previous preview.
        let start = message.text.len();
        if !push_preview(&mut message.text, texts) {
            if fresh {
                self.last_message = None;
            }
            return false;
        }
        message.text.drain(..start);
        message.role = role;
        self.message_count = Some(self.message_count.unwrap_or_default().saturating_add(1));
        true
    }
}

/// Per-entry I/O outcome: a vanished entry is no session, any other failure counts
/// as skipped so one bad file never fails its folder listing.
fn readable<T>(result: std::io::Result<T>, skipped: &mut usize) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            *skipped += 1;
            None
        }
    }
}

/// Feeds each line to `visit` until it breaks; a torn or non-UTF-8 line drops only
/// that record, never the session.
fn each_line(file: File, mut visit: impl FnMut(&str) -> ControlFlow<()>) -> std::io::Result<()> {
    let mut reader = BufReader::new(file);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        if reader.read_until(b'\n', &mut buffer)? == 0 {
            return Ok(());
        }
        if let Ok(line) = std::str::from_utf8(&buffer) {
            if visit(line).is_break() {
                return Ok(());
            }
        }
    }
}

struct Parsed {
    len: u64,
    modified: SystemTime,
    row: HistoryRow,
    last_activity: Option<DateTime<Utc>>,
}

/// Last parse of each session file; a rescan re-reads only files whose length or mtime moved.
// ponytail: entries for deleted files live for the process; evict cold entries if memory starts to matter
static PARSED: LazyLock<Mutex<HashMap<PathBuf, Parsed>>> = LazyLock::new(Mutex::default);

/// `parse`'s result for `path`, reused while the file keeps `metadata`'s length and mtime.
/// Parsing runs outside the lock; a file that grows mid-read is re-read next pass.
fn parsed(
    path: &Path,
    metadata: &std::fs::Metadata,
    parse: impl FnOnce() -> std::io::Result<(HistoryRow, Option<DateTime<Utc>>)>,
) -> std::io::Result<(HistoryRow, Option<DateTime<Utc>>)> {
    let Ok(modified) = metadata.modified() else {
        return parse();
    };
    if let Some(hit) = PARSED
        .lock()
        .get(path)
        .filter(|hit| hit.len == metadata.len() && hit.modified == modified)
    {
        return Ok((hit.row.clone(), hit.last_activity));
    }
    let (row, last_activity) = parse()?;
    PARSED.lock().insert(
        path.to_owned(),
        Parsed {
            len: metadata.len(),
            modified,
            row: row.clone(),
            last_activity,
        },
    );
    Ok((row, last_activity))
}

/// Appends `words` single-spaced to `out`, capped at 200 characters with no trailing
/// space; whether anything was appended.
fn push_words<'a>(out: &mut String, words: impl Iterator<Item = &'a str>) -> bool {
    let start = out.len();
    out.extend(
        words
            .enumerate()
            .flat_map(|(index, word)| (index != 0).then_some(' ').into_iter().chain(word.chars()))
            .take(200),
    );
    let end = start + out[start..].trim_end().len();
    out.truncate(end);
    out.len() > start
}

pub(super) fn normalize_title(raw: &str) -> Option<String> {
    let mut text = String::new();
    push_words(&mut text, raw.split_whitespace()).then_some(text)
}

/// Harness-injected text that is not conversation: a block wrapped whole in tags
/// (`<system-reminder>…</system-reminder>`, `<command-name>…</command-args>`), or a
/// bracketed harness notice. Real messages that only start with a tag are kept.
fn is_marker(text: &str) -> bool {
    let text = text.trim();
    (text
        .strip_prefix('<')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic()))
        && text.ends_with('>'))
        || [
            "[Request interrupted",
            "[Wait interrupted",
            "[budget notice]",
        ]
        .iter()
        .any(|notice| text.starts_with(notice))
}

pub(super) fn summarize_all(
    infos: Vec<axo::SessionInfo>,
) -> Vec<(PathBuf, Vec<HistoryRow>, usize)> {
    let mut folders = HashMap::<_, Vec<_>>::new();
    for info in infos {
        folders.entry(info.cwd.clone()).or_default().push(info);
    }
    folders
        .into_iter()
        .map(|(folder, infos)| {
            let (rows, skipped) = summarize(infos, &folder);
            (folder, rows, skipped)
        })
        .collect()
}

pub(super) fn summarize(infos: Vec<axo::SessionInfo>, folder: &Path) -> (Vec<HistoryRow>, usize) {
    let mut skipped = 0;
    let mut seen = HashMap::<String, ((Option<DateTime<Utc>>, i64), HistoryRow)>::new();
    for info in infos {
        let id = info.id.trim();
        if id.is_empty() || info.spawn.is_some() || info.cwd != folder {
            continue;
        }
        let Some((mut row, last_activity)) = readable(parse_row(&info.path), &mut skipped) else {
            continue;
        };
        // Prefer the latest real chat activity recorded in the journal over file mtime,
        // because opening an older session can append bookkeeping (system prompt sync,
        // model/agent selection changes) without anything happening in the chat.
        let updated =
            last_activity.or_else(|| DateTime::<Utc>::from_timestamp_millis(info.modified_at));
        let rank = (updated, info.modified_at);
        if seen.get(id).is_some_and(|(previous, _)| *previous >= rank) {
            continue;
        }
        row.id = id.to_owned();
        row.icon = info.icon;
        seen.insert(row.id.clone(), (rank, row));
    }
    let rows = seen
        .into_values()
        .map(|((updated, _), mut row)| {
            row.updated_at = updated.map(|time| time.to_rfc3339_opts(SecondsFormat::Millis, true));
            row
        })
        .collect();
    (rows, skipped)
}

fn push_preview<'a>(out: &mut String, texts: impl IntoIterator<Item = &'a str>) -> bool {
    push_words(
        out,
        texts
            .into_iter()
            .filter(|text| !is_marker(text))
            .flat_map(str::split_whitespace),
    )
}

fn assistant_text(assistant: &AssistantMessage) -> impl Iterator<Item = &str> {
    assistant.content.iter().filter_map(|block| match block {
        AssistantBlock::Text { text, .. } => Some(text.as_str()),
        AssistantBlock::Thinking { .. } | AssistantBlock::ToolCall(_) => None,
    })
}

pub(super) fn assistant_preview(assistant: &AssistantMessage) -> Option<String> {
    let mut text = String::new();
    push_preview(&mut text, assistant_text(assistant)).then_some(text)
}

/// The run endings a chat reports: not a user abort, not the end a fork writes.
pub(super) fn settled(outcome: RunOutcome, reason: Option<&str>) -> Option<SettledOutcome> {
    match outcome {
        _ if reason == Some("fork") => None,
        RunOutcome::Aborted => None,
        RunOutcome::Done => Some(SettledOutcome::Done),
        RunOutcome::Failed => Some(SettledOutcome::Failed),
        RunOutcome::Interrupted => Some(SettledOutcome::Interrupted),
    }
}

fn run_summary(
    run_id: String,
    outcome: RunOutcome,
    reason: Option<&str>,
    reply: Option<&LastMessage>,
) -> Option<ChatRunSummary> {
    let outcome = settled(outcome, reason)?;
    let detail = match outcome {
        SettledOutcome::Done => reply.map(|message| message.text.clone()),
        SettledOutcome::Failed => reason.and_then(normalize_title),
        SettledOutcome::Interrupted => Some(match reason {
            Some("restart_limit") => "Restart limit reached".to_owned(),
            _ => reason
                .and_then(normalize_title)
                .unwrap_or_else(|| "Run interrupted".to_owned()),
        }),
    };
    Some(ChatRunSummary {
        run_id,
        outcome,
        detail,
    })
}

fn activity_base(entry: &Entry) -> Option<&axo::store::EntryBase> {
    match entry {
        Entry::Submission { base, .. }
        | Entry::RunStart { base, .. }
        | Entry::RunResumed { base, .. }
        | Entry::RunEnd { base, .. }
        | Entry::Message {
            base,
            message:
                AgentMessage::Llm(Message::User(_) | Message::Assistant(_) | Message::ToolResult(_)),
            ..
        }
        | Entry::JobStart { base, .. }
        | Entry::ChildStart { base, .. }
        | Entry::JobEnd { base, .. }
        | Entry::Compaction { base, .. }
        | Entry::BranchSummary { base, .. }
        | Entry::FileRestore { base, .. } => Some(base),
        Entry::Message { .. }
        | Entry::SessionInfo { .. }
        | Entry::Steps { .. }
        | Entry::ThinkingLevelChange { .. }
        | Entry::ServiceTierChange { .. }
        | Entry::ModelChange { .. }
        | Entry::AgentChange { .. }
        | Entry::ModeChange { .. }
        | Entry::NestedToolCall { .. }
        | Entry::ScriptStore { .. }
        | Entry::HostToolCall { .. }
        | Entry::JobReceipt { .. }
        | Entry::DriverState { .. }
        | Entry::BackendChange { .. }
        | Entry::Usage { .. }
        | Entry::Side { .. }
        | Entry::Custom { .. }
        | Entry::CustomMessage { .. }
        | Entry::ContextEdit { .. }
        | Entry::Label { .. }
        | Entry::Leaf { .. }
        | Entry::SubmissionWithdrawn { .. }
        | Entry::Unknown(_) => None,
    }
}

fn record_activity(last: &mut Option<DateTime<Utc>>, base: &axo::store::EntryBase) {
    let Ok(ts) = DateTime::parse_from_rfc3339(&base.timestamp) else {
        return;
    };
    let ts = ts.with_timezone(&Utc);
    *last = Some(last.map_or(ts, |prev| prev.max(ts)));
}

fn parse_row(path: &Path) -> std::io::Result<(HistoryRow, Option<DateTime<Utc>>)> {
    let read = || -> std::io::Result<(HistoryRow, Option<DateTime<Utc>>)> {
        let mut entries = Vec::new();
        let mut notices = HashSet::new();
        let mut row = HistoryRow {
            message_count: Some(0),
            ..HistoryRow::default()
        };
        let mut header = true;
        let mut current_run = None;
        let mut last_activity = None;
        // Only reuse the indexed preview if this turn supplied it, not a prior run or the user.
        let mut has_reply = false;
        each_line(File::open(path)?, |line| {
            if std::mem::take(&mut header)
                || ![
                    "\"type\":\"submission\"",
                    "\"type\":\"message\"",
                    "\"type\":\"session_info\"",
                    "\"type\":\"run_start\"",
                    "\"type\":\"run_resumed\"",
                    "\"type\":\"run_end\"",
                    "\"type\":\"job_start\"",
                    "\"type\":\"child_start\"",
                    "\"type\":\"job_end\"",
                    "\"type\":\"compaction\"",
                    "\"type\":\"branch_summary\"",
                    "\"type\":\"file_restore\"",
                ]
                .iter()
                .any(|kind| line.contains(kind))
            {
                return ControlFlow::Continue(());
            }
            let Ok(entry) = serde_json::from_str::<Entry>(line) else {
                return ControlFlow::Continue(());
            };
            if let Some(base) = activity_base(&entry) {
                record_activity(&mut last_activity, base);
            }
            // Count stored user/assistant messages with text, not submissions,
            // tool-only replies, system messages, or branch/navigation records.
            match entry {
                Entry::Submission {
                    submission_id,
                    kind: axo::SubmissionKind::Quiet | axo::SubmissionKind::Mail,
                    ..
                } => {
                    notices.insert(submission_id);
                }
                Entry::RunStart { run_id, .. } | Entry::RunResumed { run_id, .. } => {
                    row.last_run = None;
                    current_run = Some(run_id);
                    has_reply = false;
                }
                Entry::RunEnd {
                    run_id,
                    outcome,
                    reason,
                    ..
                } => {
                    let matches = current_run.take().as_ref() == Some(&run_id);
                    let reply = row.last_message.as_ref().filter(|_| matches && has_reply);
                    row.last_run = run_summary(run_id, outcome, reason.as_deref(), reply);
                }
                Entry::Message {
                    message: AgentMessage::Llm(Message::User(user)),
                    submission_id,
                    ..
                } => {
                    has_reply = false;
                    if !submission_id
                        .as_ref()
                        .is_some_and(|id| notices.contains(id))
                    {
                        row.push_message(
                            MessageRole::User,
                            user.content.iter().filter_map(|block| match block {
                                UserBlock::Text { text } => Some(text.as_str()),
                                UserBlock::Image { .. } => None,
                            }),
                        );
                    }
                }
                Entry::Message {
                    message: AgentMessage::Llm(Message::Assistant(assistant)),
                    ..
                } => {
                    row.model = Some(format!("{}/{}", assistant.provider, assistant.model));
                    has_reply |= row.push_message(MessageRole::Agent, assistant_text(&assistant));
                }
                entry @ (Entry::Submission { .. } | Entry::SessionInfo { .. }) => {
                    entries.push(entry)
                }
                _ => {}
            }
            ControlFlow::Continue(())
        })?;
        row.title = convert::title_of(entries.iter());
        Ok((row, last_activity))
    };
    let metadata = std::fs::metadata(path)?;
    parsed(path, &metadata, read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::io::Write;

    #[test]
    fn markers_are_whole_tag_blocks_or_harness_notices() {
        for marker in [
            "<system-reminder>x</system-reminder>",
            " \n<command-name>/clear</command-name>\n<command-args></command-args>",
            "<environment_context>m</environment_context>",
            "[Request interrupted by user]",
            "[Wait interrupted by message]\n<irc from=\"parent\">hi</irc>",
            "[budget notice] wrap up",
        ] {
            assert!(is_marker(marker), "{marker:?} should be a marker");
        }
        for text in [
            "<svg viewBox=\"0 0 1 1\"></svg> make it blue",
            "<!DOCTYPE html><html></html>",
            "< 3 apples",
            "[Workflow harness — user request] do it",
        ] {
            assert!(!is_marker(text), "{text:?} should be conversation");
        }

        let mut row = HistoryRow {
            message_count: Some(0),
            ..Default::default()
        };
        row.push_message(MessageRole::User, ["first"]);
        row.push_message(MessageRole::Agent, ["<system-reminder>x</system-reminder>"]);
        row.push_message(MessageRole::User, ["<svg></svg>  make", " it blue "]);
        assert_eq!(row.message_count, Some(2));
        assert_eq!(
            row.last_message,
            Some(LastMessage {
                role: MessageRole::User,
                text: "<svg></svg> make it blue".into(),
            })
        );
    }

    #[test]
    fn indexed_outcome_is_scoped_to_the_run_and_last_delivered_turn() {
        use axo_ai::testing::{reply_text, reply_tool_calls};
        use serde_json::json;

        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{{}}").unwrap();
        let mut append = |mut entry: serde_json::Value| {
            entry["id"] = json!("entry");
            entry["timestamp"] = json!("2026-11-30T10:00:00Z");
            writeln!(file, "{entry}").unwrap();
            parse_row(file.path()).unwrap().0
        };
        let message = |msg| json!({"type":"message", "message": AgentMessage::Llm(msg)});
        let start = |id: &str| json!({"type":"run_start", "runId":id});
        let end =
            |id: &str, outcome: &str| json!({"type":"run_end", "runId":id, "outcome":outcome});
        let reply = || message(Message::Assistant(reply_text("Ready\n  for review")));
        append(start("a"));
        append(reply());
        append(message(Message::Assistant(reply_tool_calls(&[(
            "call",
            "ask",
            json!({}),
        )]))));
        let row = append(end("a", "done"));
        assert_eq!(row.message_count, Some(1));
        assert_eq!(
            row.last_run.unwrap().detail.as_deref(),
            Some("Ready for review")
        );
        assert!(append(start("b")).last_run.is_none());
        assert!(append(end("b", "done")).last_run.unwrap().detail.is_none());
        append(start("c"));
        append(reply());
        append(message(Message::User(axo_ai::UserMessage {
            content: vec![UserBlock::Text {
                text: "Another request".into(),
            }],
            timestamp: 0,
        })));
        let row = append(end("c", "done"));
        assert!(row.last_run.unwrap().detail.is_none());
        assert_eq!(row.last_message.unwrap().role, MessageRole::User);

        let mut failed = end("d", "failed");
        failed["reason"] = json!(" Network\n timeout ");
        let failure = append(failed).last_run.unwrap();
        assert_eq!(failure.outcome, SettledOutcome::Failed);
        assert_eq!(failure.detail.as_deref(), Some("Network timeout"));
        assert!(
            append(json!({"type":"run_resumed", "runId":"e", "attempt":1}))
                .last_run
                .is_none()
        );
        let mut interrupted = end("e", "interrupted");
        interrupted["reason"] = json!("restart_limit");
        let recovery = append(interrupted.clone()).last_run.unwrap();
        assert_eq!(recovery.outcome, SettledOutcome::Interrupted);
        assert_eq!(recovery.detail.as_deref(), Some("Restart limit reached"));
        interrupted["reason"] = json!("fork");
        assert!(append(interrupted).last_run.is_none());
        assert!(append(end("f", "aborted")).last_run.is_none());
    }

    #[test]
    fn listing_keeps_the_newest_normalized_id_and_reports_unreadable_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        for (name, title) in [("old", "Old"), ("new", "  New   title  ")] {
            let entry = serde_json::json!({
                "type": "session_info", "id": "entry", "timestamp": "2026-11-30T10:00:00Z", "name": title,
            });
            std::fs::write(folder.join(name), format!("{{}}\n{entry}\n")).unwrap();
        }
        std::fs::create_dir(folder.join("cannot-read")).unwrap();
        let info = |name: &str, id: &str, modified_at, cwd: &Path| axo::SessionInfo {
            path: folder.join(name),
            id: id.into(),
            timestamp: String::new(),
            cwd: cwd.to_owned(),
            parent_session: None,
            spawn: None,
            modified_at,
            name: None,
            icon: None,
            source: None,
            backend: axo::SessionBackend::Native,
        };
        let (rows, skipped) = summarize(
            vec![
                info("old", "same", 10, folder),
                info("new", " same ", 20, folder),
                info("cannot-read", "same", 30, folder),
                info("old", "elsewhere", 40, &folder.join("different")),
            ],
            folder,
        );
        assert_eq!(skipped, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "same");
        assert_eq!(rows[0].title.as_deref(), Some("New title"));
        assert_eq!(
            rows[0].updated_at.as_deref(),
            Some("1970-01-01T00:00:00.020Z")
        );
    }

    #[test]
    fn parsed_rereads_only_changed_files() {
        let path =
            std::env::temp_dir().join(format!("axome-parsed-{}.jsonl", uuid::Uuid::new_v4()));
        std::fs::write(&path, "one\n").unwrap();
        let parses = Cell::new(0);
        let read = || {
            let metadata = std::fs::metadata(&path).unwrap();
            parsed(&path, &metadata, || {
                parses.set(parses.get() + 1);
                Ok((
                    HistoryRow {
                        title: Some(std::fs::read_to_string(&path)?),
                        ..HistoryRow::default()
                    },
                    None,
                ))
            })
            .unwrap()
            .0
        };

        let first = read();
        assert_eq!(parses.get(), 1);
        assert_eq!(read(), first);
        assert_eq!(parses.get(), 1);

        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"two\n")
            .unwrap();
        assert!(read().title.unwrap().contains("two"));
        assert_eq!(parses.get(), 2);

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn updated_at_tracks_last_activity_not_open_bookkeeping_or_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let path = folder.join("session.jsonl");
        let lines = [
            serde_json::json!({"type": "session", "version": 1, "id": "s1", "timestamp": "2026-12-20T10:00:00Z", "cwd": folder}),
            serde_json::json!({
                "type": "message",
                "id": "m1",
                "timestamp": "2026-12-20T10:01:00.000Z",
                "message": {"role": "user", "content": [{"type": "text", "text": "hello"}], "timestamp": 1}
            }),
            serde_json::json!({
                "type": "run_end",
                "id": "r1",
                "timestamp": "2026-12-20T10:02:00.000Z",
                "runId": "run-1",
                "outcome": "done"
            }),
            // Bookkeeping appended when the session is merely reopened days later.
            serde_json::json!({
                "type": "model_change",
                "id": "mc1",
                "timestamp": "2026-12-23T22:00:00.000Z",
                "provider": "openai",
                "modelId": "gpt-5"
            }),
            serde_json::json!({
                "type": "message",
                "id": "sys1",
                "timestamp": "2026-12-23T22:00:01.000Z",
                "message": {"role": "system", "sections": [{"name": "date", "content": "2026-12-23"}], "timestamp": 2}
            }),
            serde_json::json!({
                "type": "session_info",
                "id": "si1",
                "timestamp": "2026-12-23T22:00:02.000Z",
                "name": "Old chat"
            }),
        ];
        let body = lines
            .iter()
            .map(serde_json::Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&path, body).unwrap();

        let (rows, skipped) = summarize(
            vec![axo::SessionInfo {
                path,
                id: "s1".into(),
                timestamp: "2026-12-20T10:00:00Z".into(),
                cwd: folder.to_owned(),
                parent_session: None,
                spawn: None,
                // File mtime was bumped to "now" when the session was reopened.
                modified_at: DateTime::parse_from_rfc3339("2026-12-23T22:00:05.000Z")
                    .unwrap()
                    .timestamp_millis(),
                name: None,
                icon: None,
                source: None,
                backend: axo::SessionBackend::Native,
            }],
            folder,
        );
        assert_eq!(skipped, 0);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].updated_at.as_deref(),
            Some("2026-12-20T10:02:00.000Z")
        );
    }
}
