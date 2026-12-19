//! Axo journal summaries for the folder session index.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use axo::store::Entry;
use axome_protocol::session::{LastMessage, MessageRole};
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
    pub message_count: Option<u32>,
    pub updated_at: Option<String>,
    pub model: Option<String>,
}

impl HistoryRow {
    /// Counts one user/assistant record with conversation text and makes it the last
    /// message, reusing the preview's buffer. Blank and marker blocks drop out; a record
    /// with nothing left (tool-only, meta, markers) leaves the row untouched. Rows that
    /// read a whole conversation start at `message_count: Some(0)`.
    fn push_message<'a>(&mut self, role: MessageRole, texts: impl IntoIterator<Item = &'a str>) {
        let words = texts
            .into_iter()
            .filter(|text| !is_marker(text))
            .flat_map(str::split_whitespace);
        let fresh = self.last_message.is_none();
        let message = self.last_message.get_or_insert_with(|| LastMessage {
            role,
            text: String::new(),
        });
        // Append after the old preview and drain it only once new text arrived, so an
        // empty record keeps the previous preview.
        let start = message.text.len();
        if !push_words(&mut message.text, words) {
            if fresh {
                self.last_message = None;
            }
            return;
        }
        message.text.drain(..start);
        message.role = role;
        self.message_count = Some(self.message_count.unwrap_or_default().saturating_add(1));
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
}

/// Last parse of each session file; a rescan re-reads only files whose length or mtime moved.
// ponytail: entries for deleted files live for the process; evict cold entries if memory starts to matter
static PARSED: LazyLock<Mutex<HashMap<PathBuf, Parsed>>> = LazyLock::new(Mutex::default);

/// `parse`'s result for `path`, reused while the file keeps `metadata`'s length and mtime.
/// Parsing runs outside the lock; a file that grows mid-read is re-read next pass.
fn parsed(
    path: &Path,
    metadata: &std::fs::Metadata,
    parse: impl FnOnce() -> std::io::Result<HistoryRow>,
) -> std::io::Result<HistoryRow> {
    let Ok(modified) = metadata.modified() else {
        return parse();
    };
    if let Some(hit) = PARSED
        .lock()
        .get(path)
        .filter(|hit| hit.len == metadata.len() && hit.modified == modified)
    {
        return Ok(hit.row.clone());
    }
    let row = parse()?;
    PARSED.lock().insert(
        path.to_owned(),
        Parsed {
            len: metadata.len(),
            modified,
            row: row.clone(),
        },
    );
    Ok(row)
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
    let mut seen = HashMap::<String, (Option<DateTime<Utc>>, HistoryRow)>::new();
    for info in infos {
        let id = info.id.trim();
        if id.is_empty() || info.spawn.is_some() || info.cwd != folder {
            continue;
        }
        let Some(mut row) = readable(parse_row(&info.path), &mut skipped) else {
            continue;
        };
        let updated = DateTime::<Utc>::from_timestamp_millis(info.modified_at);
        if seen
            .get(id)
            .is_some_and(|(previous, _)| *previous >= updated)
        {
            continue;
        }
        row.id = id.to_owned();
        row.icon = info.icon;
        row.updated_at = updated.map(|time| time.to_rfc3339_opts(SecondsFormat::Millis, true));
        seen.insert(row.id.clone(), (updated, row));
    }
    (seen.into_values().map(|(_, row)| row).collect(), skipped)
}

fn message_text(message: &axo_ai::Message) -> impl Iterator<Item = &str> {
    let (user, assistant) = match message {
        axo_ai::Message::User(user) => (Some(user), None),
        axo_ai::Message::Assistant(assistant) => (None, Some(assistant)),
        axo_ai::Message::System(_) | axo_ai::Message::ToolResult(_) => (None, None),
    };
    user.into_iter()
        .flat_map(|user| &user.content)
        .filter_map(|block| match block {
            axo_ai::UserBlock::Text { text } => Some(text.as_str()),
            axo_ai::UserBlock::Image { .. } => None,
        })
        .chain(
            assistant
                .into_iter()
                .flat_map(|assistant| &assistant.content)
                .filter_map(|block| match block {
                    axo_ai::AssistantBlock::Text { text, .. } => Some(text.as_str()),
                    axo_ai::AssistantBlock::Thinking { .. }
                    | axo_ai::AssistantBlock::ToolCall(_) => None,
                }),
        )
}

fn parse_row(path: &Path) -> std::io::Result<HistoryRow> {
    let read = || -> std::io::Result<HistoryRow> {
        let mut entries = Vec::new();
        let mut notices = HashSet::new();
        let mut row = HistoryRow {
            message_count: Some(0),
            ..HistoryRow::default()
        };
        let mut header = true;
        each_line(File::open(path)?, |line| {
            if std::mem::take(&mut header)
                || ![
                    "\"type\":\"submission\"",
                    "\"type\":\"message\"",
                    "\"type\":\"session_info\"",
                ]
                .iter()
                .any(|kind| line.contains(kind))
            {
                return ControlFlow::Continue(());
            }
            let Ok(entry) = serde_json::from_str::<Entry>(line) else {
                return ControlFlow::Continue(());
            };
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
                Entry::Message {
                    message: axo_agent::AgentMessage::Llm(message @ axo_ai::Message::User(_)),
                    submission_id,
                    ..
                } if !submission_id
                    .as_ref()
                    .is_some_and(|id| notices.contains(id)) =>
                {
                    row.push_message(MessageRole::User, message_text(&message))
                }
                Entry::Message {
                    message: axo_agent::AgentMessage::Llm(message @ axo_ai::Message::Assistant(_)),
                    ..
                } => {
                    if let axo_ai::Message::Assistant(assistant) = &message {
                        row.model = Some(format!("{}/{}", assistant.provider, assistant.model));
                    }
                    row.push_message(MessageRole::Agent, message_text(&message));
                }
                entry @ (Entry::Submission { .. } | Entry::SessionInfo { .. }) => {
                    entries.push(entry)
                }
                Entry::Message { .. }
                | Entry::ThinkingLevelChange { .. }
                | Entry::ServiceTierChange { .. }
                | Entry::ModelChange { .. }
                | Entry::AgentChange { .. }
                | Entry::ModeChange { .. }
                | Entry::JobStart { .. }
                | Entry::ChildStart { .. }
                | Entry::JobEnd { .. }
                | Entry::FileRestore { .. }
                | Entry::NestedToolCall { .. }
                | Entry::ScriptStore { .. }
                | Entry::Usage { .. }
                | Entry::Side { .. }
                | Entry::Compaction { .. }
                | Entry::BranchSummary { .. }
                | Entry::Custom { .. }
                | Entry::CustomMessage { .. }
                | Entry::ContextEdit { .. }
                | Entry::Label { .. }
                | Entry::Leaf { .. }
                | Entry::RunStart { .. }
                | Entry::RunEnd { .. }
                | Entry::RunResumed { .. }
                | Entry::SubmissionWithdrawn { .. }
                | Entry::Unknown(_) => {}
            }
            ControlFlow::Continue(())
        })?;
        row.title = convert::title_of(entries.iter());
        Ok(row)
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
                Ok(HistoryRow {
                    title: Some(std::fs::read_to_string(&path)?),
                    ..HistoryRow::default()
                })
            })
            .unwrap()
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
}
