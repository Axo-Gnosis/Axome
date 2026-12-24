//! Folder-checked, linewise projection of one persisted session journal into tree records.
//!
//! Decoding is deliberately tolerant and independent of axo's typed `Entry`: legacy
//! `parent_id` links and entries the typed model would drop must still show up in the tree.

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use super::convert;
use axome_protocol::chat::{
    ChatTreeAssistantBlock, ChatTreeJournal, ChatTreeRecord, ChatTreeRecordKind,
};
use serde_json::Value;

/// Reads the journal of session `id` in `folder`: the held session's file when given, else the
/// first matching file under `sessions_root`. `None` when no file passes validation.
pub(super) fn read(
    held: Option<&Path>,
    sessions_root: &Path,
    folder: &Path,
    id: &str,
) -> Option<ChatTreeJournal> {
    match held {
        Some(path) => read_verified(path, folder, id),
        None => candidates(sessions_root, id)
            .into_iter()
            .find_map(|path| read_verified(&path, folder, id)),
    }
}

/// Regular files named `<id>.jsonl` or `*_<id>.jsonl` under `root`, without following symlinks.
fn candidates(root: &Path, id: &str) -> Vec<PathBuf> {
    let suffix = format!("_{id}.jsonl");
    let exact = format!("{id}.jsonl");
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name == exact || name.ends_with(&suffix))
            {
                found.push(path);
            }
        }
    }
    found
}

/// Opens `path` without following a final symlink or blocking on special files, then checks
/// the descriptor is a regular file whose header names `id` in `folder`.
fn read_verified(path: &Path, folder: &Path, id: &str) -> Option<ChatTreeJournal> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut lines = BufReader::new(file).lines();
    let header: axo::Header = serde_json::from_str(lines.next()?.ok()?.trim()).ok()?;
    if header.id != id || header.cwd != folder {
        return None;
    }
    Some(decode(lines.map_while(Result::ok)))
}

fn decode(lines: impl Iterator<Item = String>) -> ChatTreeJournal {
    let mut journal = ChatTreeJournal::default();
    for line in lines {
        let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(ty) = val.get("type").and_then(Value::as_str) else {
            continue;
        };
        match ty {
            "session" => {}
            "label" => {
                let target = val
                    .get("targetId")
                    .or_else(|| val.get("target_id"))
                    .and_then(Value::as_str);
                if let (Some(target), Some(label)) =
                    (target, val.get("label").and_then(Value::as_str))
                {
                    journal.labels.push((target.to_owned(), label.to_owned()));
                }
            }
            _ => {
                let Some(id) = val.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let parent_id = val
                    .get("parentId")
                    .or_else(|| val.get("parent_id"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                journal.records.push(ChatTreeRecord {
                    id: id.to_owned(),
                    parent_id,
                    kind: kind(ty, &val),
                });
            }
        }
    }
    journal
}

fn kind(ty: &str, val: &Value) -> ChatTreeRecordKind {
    let str_field = |name: &str| val.get(name).and_then(Value::as_str).unwrap_or("");
    match ty {
        "message" => message(val.get("message").unwrap_or(val)),
        "compaction" => ChatTreeRecordKind::Compaction {
            tokens_before: val
                .get("tokensBefore")
                .or_else(|| val.get("tokens_before"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            reason: val
                .get("reason")
                .cloned()
                .and_then(|v| serde_json::from_value::<axo::store::CompactionReason>(v).ok())
                .map(convert::compaction_reason),
        },
        "backend_change" => {
            let from = val
                .get("from")
                .cloned()
                .and_then(|v| serde_json::from_value::<axo::SessionBackend>(v).ok());
            let to = val
                .get("to")
                .cloned()
                .and_then(|v| serde_json::from_value::<axo::SessionBackend>(v).ok());
            match (from, to) {
                (Some(from), Some(to)) => ChatTreeRecordKind::BackendChange {
                    from: convert::backend(&from),
                    to: convert::backend(&to),
                    seeded: val.get("seeded").and_then(Value::as_bool).unwrap_or(false),
                },
                _ => ChatTreeRecordKind::Skipped,
            }
        }
        "branch_summary" => ChatTreeRecordKind::BranchSummary {
            summary: str_field("summary").to_owned(),
        },
        "model_change" => ChatTreeRecordKind::ModelChange {
            provider: str_field("provider").to_owned(),
            model_id: val
                .get("modelId")
                .or_else(|| val.get("model_id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        },
        "thinking_level_change" | "service_tier_change" | "agent_change" | "mode_change" => {
            ChatTreeRecordKind::SetupChange {
                kind: ty.to_owned(),
            }
        }
        _ => ChatTreeRecordKind::Skipped,
    }
}

fn message(msg: &Value) -> ChatTreeRecordKind {
    let content = msg.get("content");
    match msg.get("role").and_then(Value::as_str).unwrap_or("") {
        "toolResult" | "tool_result" | "system" => ChatTreeRecordKind::Skipped,
        "user" => {
            let text = match content {
                Some(Value::Array(blocks)) => blocks
                    .iter()
                    .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|block| block.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" "),
                Some(Value::String(text)) => text.clone(),
                _ => String::new(),
            };
            ChatTreeRecordKind::User { text }
        }
        _ => ChatTreeRecordKind::Assistant {
            blocks: content
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(
                    |block| match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "toolCall" | "tool_call" => Some(ChatTreeAssistantBlock::Tool {
                            name: block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("tool")
                                .to_owned(),
                            arguments: block.get("arguments").cloned().unwrap_or(Value::Null),
                        }),
                        "text" => block
                            .get("text")
                            .and_then(Value::as_str)
                            .map(|text| ChatTreeAssistantBlock::Text(text.to_owned())),
                        _ => None,
                    },
                )
                .collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::time::{Duration, Instant};

    const ID: &str = "019a-session";

    fn header(id: &str, cwd: &Path) -> String {
        json!({"type": "session", "version": 3, "id": id, "timestamp": "2026-01-01T00:00:00.000Z", "cwd": cwd})
            .to_string()
    }

    fn write(path: &Path, header: &str, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{header}\n{body}")).unwrap();
    }

    fn mkfifo(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let c = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }

    fn user(text: &str) -> ChatTreeRecordKind {
        ChatTreeRecordKind::User { text: text.into() }
    }

    /// The CLI's former `tree/journal.rs` fixture plus every field alias it accepted.
    const FIXTURE: &str = r#"not json
{"type":"message","id":"u","role":"user","content":"hi"}
{"type":"message","id":"a","parentId":"u","role":"assistant","content":[{"type":"toolCall"},{"type":"tool_call","name":"read","arguments":{"path":"x"}},{"type":"text","text":"ok"},{"type":"image"}]}
{"type":"message","id":"r","parent_id":"a","role":"toolResult"}
{"type":"message","id":"r2","parentId":"r","message":{"role":"tool_result"}}
{"type":"message","id":"b","parentId":"r","role":"user","content":"B"}
{"type":"message","id":"c","parentId":"r","message":{"role":"user","content":[{"type":"text","text":"C1"},{"type":"image"},{"type":"text","text":"C2"}]}}
{"type":"label","target_id":"c","label":"saved"}
{"type":"label","targetId":"c","label":null}
{"type":"label","targetId":"b","label":"first"}
{"type":"compaction","id":"k","parentId":"c","tokensBefore":12000}
{"type":"compaction","id":"k2","parent_id":"k","tokens_before":5}
{"type":"branch_summary","id":"s","parentId":"k2","summary":"went left"}
{"type":"model_change","id":"m","parentId":"s","provider":"p","modelId":"x"}
{"type":"model_change","id":"m2","parentId":"m","provider":"p","model_id":"y"}
{"type":"agent_change","id":"g","parentId":"m2"}
{"type":"custom","id":"z","parentId":"g"}
{"type":"message","parentId":"g","role":"user","content":"no id"}
{"type":"session","id":"other"}
"#;

    #[test]
    fn decode_keeps_aliases_raw_parents_and_skips_malformed_lines() {
        let journal = decode(FIXTURE.lines().map(ToOwned::to_owned));
        let got: Vec<_> = journal
            .records
            .iter()
            .map(|r| (r.id.as_str(), r.parent_id.as_deref(), r.kind.clone()))
            .collect();
        let tool = |name: &str, arguments| ChatTreeAssistantBlock::Tool {
            name: name.into(),
            arguments,
        };
        assert_eq!(
            got,
            [
                ("u", None, user("hi")),
                (
                    "a",
                    Some("u"),
                    ChatTreeRecordKind::Assistant {
                        blocks: vec![
                            tool("tool", Value::Null),
                            tool("read", json!({"path": "x"})),
                            ChatTreeAssistantBlock::Text("ok".into()),
                        ]
                    }
                ),
                ("r", Some("a"), ChatTreeRecordKind::Skipped),
                ("r2", Some("r"), ChatTreeRecordKind::Skipped),
                ("b", Some("r"), user("B")),
                ("c", Some("r"), user("C1 C2")),
                (
                    "k",
                    Some("c"),
                    ChatTreeRecordKind::Compaction {
                        tokens_before: 12000,
                        reason: None,
                    }
                ),
                (
                    "k2",
                    Some("k"),
                    ChatTreeRecordKind::Compaction {
                        tokens_before: 5,
                        reason: None,
                    }
                ),
                (
                    "s",
                    Some("k2"),
                    ChatTreeRecordKind::BranchSummary {
                        summary: "went left".into()
                    }
                ),
                (
                    "m",
                    Some("s"),
                    ChatTreeRecordKind::ModelChange {
                        provider: "p".into(),
                        model_id: "x".into()
                    }
                ),
                (
                    "m2",
                    Some("m"),
                    ChatTreeRecordKind::ModelChange {
                        provider: "p".into(),
                        model_id: "y".into()
                    }
                ),
                (
                    "g",
                    Some("m2"),
                    ChatTreeRecordKind::SetupChange {
                        kind: "agent_change".into()
                    }
                ),
                ("z", Some("g"), ChatTreeRecordKind::Skipped),
            ]
        );
        // A null label is ignored rather than clearing the earlier one.
        assert_eq!(
            journal.labels,
            [
                ("c".to_owned(), "saved".to_owned()),
                ("b".to_owned(), "first".to_owned())
            ]
        );
    }

    #[test]
    fn header_must_name_the_session_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("project");
        let root = dir.path().join("sessions");
        let path = root.join("--p--").join(format!("t_{ID}.jsonl"));
        let body = r#"{"type":"message","id":"u","role":"user","content":"hi"}"#;

        write(&path, &header(ID, &folder), body);
        assert_eq!(
            read(Some(&path), &root, &folder, ID).unwrap().records.len(),
            1
        );
        assert_eq!(read(None, &root, &folder, ID).unwrap().records.len(), 1);
        assert!(read(Some(&path), &root, &dir.path().join("elsewhere"), ID).is_none());

        write(&path, &header("019a-other", &folder), body);
        assert!(read(Some(&path), &root, &folder, ID).is_none());
        assert!(read(None, &root, &folder, ID).is_none());

        write(&path, "{\"type\":\"session\",", body);
        assert!(read(Some(&path), &root, &folder, ID).is_none());
        write(&path, "", body);
        assert!(read(None, &root, &folder, ID).is_none());
    }

    #[test]
    fn held_miss_skips_a_colliding_folder_in_the_same_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let (dash, nested) = (dir.path().join("x/a-b"), dir.path().join("x/a/b"));
        let root = dir.path().join("sessions");
        // Both folders encode to the same axo bucket directory.
        let bucket = root.join("--bucket--");
        write(
            &bucket.join(format!("1_{ID}.jsonl")),
            &header(ID, &dash),
            r#"{"type":"message","id":"dash","role":"user","content":"d"}"#,
        );
        write(
            &bucket.join(format!("2_{ID}.jsonl")),
            &header(ID, &nested),
            r#"{"type":"message","id":"nested","role":"user","content":"n"}"#,
        );
        let only = |folder: &Path| {
            let journal = read(None, &root, folder, ID).unwrap();
            assert_eq!(journal.records.len(), 1);
            journal.records[0].id.clone()
        };
        assert_eq!(only(&dash), "dash");
        assert_eq!(only(&nested), "nested");
        assert!(read(None, &root, &dir.path().join("x/a"), ID).is_none());
    }

    #[test]
    fn special_and_symlinked_candidates_are_rejected_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("project");
        let root = dir.path().join("sessions");
        let bucket = root.join("--project--");
        let fifo = bucket.join(format!("0_{ID}.jsonl"));
        mkfifo(&fifo);
        let real = dir.path().join("outside.jsonl");
        write(
            &real,
            &header(ID, &folder),
            r#"{"type":"message","id":"u","role":"user","content":"hi"}"#,
        );
        let link = bucket.join(format!("1_{ID}.jsonl"));
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let started = Instant::now();
        assert!(read(None, &root, &folder, ID).is_none());
        assert!(read(Some(&fifo), &root, &folder, ID).is_none());
        assert!(read(Some(&link), &root, &folder, ID).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));

        // A valid regular sibling is still found past the rejected ones.
        std::fs::copy(&real, bucket.join(format!("2_{ID}.jsonl"))).unwrap();
        assert_eq!(read(None, &root, &folder, ID).unwrap().records.len(), 1);
    }

    #[test]
    fn decode_parses_real_compaction_and_backend_change_entries() {
        use axo::store::{CompactionReason, Entry, EntryBase, EntryId};
        use axo::SessionBackend;
        use axome_protocol::chat::{ChatBackend, ChatCompactionReason};

        let compaction = Entry::Compaction {
            base: EntryBase::new(EntryId("k".into()), None),
            summary: "seeded".into(),
            first_kept_entry_id: EntryId("k".into()),
            preserved_user_ids: Vec::new(),
            tokens_before: 4200,
            details: None,
            usage: None,
            from_hook: None,
            reason: Some(CompactionReason::BackendSwitch),
            focus: None,
            system_message: None,
        };
        let to_driver = Entry::BackendChange {
            base: EntryBase::new(EntryId("b1".into()), Some(EntryId("k".into()))),
            from: SessionBackend::Native,
            to: SessionBackend::Driver {
                driver: "fake".into(),
            },
            seeded: true,
        };
        let to_native = Entry::BackendChange {
            base: EntryBase::new(EntryId("b2".into()), Some(EntryId("b1".into()))),
            from: SessionBackend::Driver {
                driver: "fake".into(),
            },
            to: SessionBackend::Native,
            seeded: false,
        };
        let lines = vec![
            serde_json::to_string(&compaction).unwrap(),
            serde_json::to_string(&to_driver).unwrap(),
            serde_json::to_string(&to_native).unwrap(),
            json!({"type": "backend_change", "id": "bad", "parentId": "b2", "from": "bogus"})
                .to_string(),
        ];
        // `seeded: false` is omitted in JSONL and must default to false.
        assert!(!lines[2].contains("seeded"), "{}", lines[2]);

        let journal = decode(lines.into_iter());
        let got: Vec<_> = journal
            .records
            .iter()
            .map(|r| (r.id.as_str(), r.parent_id.as_deref(), r.kind.clone()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "k",
                    None,
                    ChatTreeRecordKind::Compaction {
                        tokens_before: 4200,
                        reason: Some(ChatCompactionReason::BackendSwitch),
                    }
                ),
                (
                    "b1",
                    Some("k"),
                    ChatTreeRecordKind::BackendChange {
                        from: ChatBackend::Native,
                        to: ChatBackend::Driver {
                            driver: "fake".into()
                        },
                        seeded: true,
                    }
                ),
                (
                    "b2",
                    Some("b1"),
                    ChatTreeRecordKind::BackendChange {
                        from: ChatBackend::Driver {
                            driver: "fake".into()
                        },
                        to: ChatBackend::Native,
                        seeded: false,
                    }
                ),
                ("bad", Some("b2"), ChatTreeRecordKind::Skipped),
            ]
        );
    }
}
