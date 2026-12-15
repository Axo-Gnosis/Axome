use super::{first_line_preview, AssistantRows, SessionTree, TreeNode, TreeNodeKind};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub(crate) fn load_local_tree(data_dir: &Path, session_id: &str) -> Option<SessionTree> {
    let path = find_session_jsonl(&data_dir.join("axo/sessions"), session_id)?;
    parse(BufReader::new(File::open(path).ok()?))
}

fn parse(reader: impl BufRead) -> Option<SessionTree> {
    let mut tree = SessionTree::default();
    let mut labels: HashMap<String, String> = HashMap::new();
    // Maps raw journal entry ID -> the tail display-node ID produced for it
    // (so children of an assistant entry attach after its expanded tool rows).
    let mut tail_of: HashMap<String, String> = HashMap::new();

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(ty) = val.get("type").and_then(|v| v.as_str()) else {
            continue;
        };
        if ty == "session" {
            continue;
        }
        if ty == "label" {
            if let (Some(target), Some(label)) = (
                val.get("targetId")
                    .or_else(|| val.get("target_id"))
                    .and_then(|v| v.as_str()),
                val.get("label").and_then(|v| v.as_str()),
            ) {
                labels.insert(target.to_owned(), label.to_owned());
            }
            continue;
        }
        let Some(id) = val.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let raw_parent = val
            .get("parentId")
            .or_else(|| val.get("parent_id"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let mapped_parent = raw_parent
            .as_ref()
            .map(|p| tail_of.get(p).cloned().unwrap_or_else(|| p.clone()));

        let nodes = expand_jsonl_entry(id, mapped_parent, ty, &val);
        if nodes.is_empty() {
            // Keep parent chain intact across skipped entries (e.g. toolResult).
            if let Some(p) = raw_parent {
                let resolved = tail_of.get(&p).cloned().unwrap_or(p);
                tail_of.insert(id.to_owned(), resolved);
            }
            continue;
        }
        let last_id = nodes.last().unwrap().id.clone();
        for node in nodes {
            tree.push_node(node);
        }
        tail_of.insert(id.to_owned(), last_id);
    }

    for (target, label) in labels {
        if let Some(node) = tree.nodes.get_mut(&target) {
            node.label = Some(label);
        }
    }

    if tree.nodes.is_empty() {
        None
    } else {
        Some(tree)
    }
}

fn find_session_jsonl(sessions_dir: &Path, session_id: &str) -> Option<PathBuf> {
    if !sessions_dir.exists() {
        return None;
    }
    let suffix = format!("_{session_id}.jsonl");
    let exact = format!("{session_id}.jsonl");
    let mut stack = vec![sessions_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if !kind.is_file() {
                continue;
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.ends_with(&suffix) || name == exact {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn expand_jsonl_entry(
    entry_id: &str,
    parent_id: Option<String>,
    ty: &str,
    val: &Value,
) -> Vec<TreeNode> {
    match ty {
        "message" => {
            let msg = val.get("message").unwrap_or(val);
            let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
            if role == "toolResult" || role == "tool_result" || role == "system" {
                return Vec::new();
            }
            if role == "user" {
                let mut text = String::new();
                if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
                    for b in arr {
                        if b.get("type").and_then(|v| v.as_str()) == Some("text") {
                            if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                                if !text.is_empty() {
                                    text.push(' ');
                                }
                                text.push_str(t);
                            }
                        }
                    }
                } else if let Some(s) = msg.get("content").and_then(|v| v.as_str()) {
                    text.push_str(s);
                }
                return vec![TreeNode {
                    id: entry_id.to_owned(),
                    entry_id: entry_id.to_owned(),
                    parent_id,
                    kind: TreeNodeKind::User,
                    summary: first_line_preview(&text, 96),
                    label: None,
                }];
            }

            let mut rows = AssistantRows::new(entry_id, parent_id);
            if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
                for block in arr {
                    match block.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "toolCall" | "tool_call" => {
                            let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("tool");
                            let args = block.get("arguments").unwrap_or(&Value::Null);
                            rows.tool(name, args);
                        }
                        "text" => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                rows.text(text);
                            }
                        }
                        _ => {}
                    }
                }
            }
            rows.finish()
        }
        "compaction" => {
            let tokens = val
                .get("tokensBefore")
                .or_else(|| val.get("tokens_before"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let title = if tokens > 0 {
                format!("[compaction: {}k tokens]", tokens / 1000)
            } else {
                "[compaction]".to_owned()
            };
            vec![TreeNode {
                id: entry_id.to_owned(),
                entry_id: entry_id.to_owned(),
                parent_id,
                kind: TreeNodeKind::Compaction,
                summary: title,
                label: None,
            }]
        }
        "branch_summary" => {
            let s = val.get("summary").and_then(|v| v.as_str()).unwrap_or("");
            vec![TreeNode {
                id: entry_id.to_owned(),
                entry_id: entry_id.to_owned(),
                parent_id,
                kind: TreeNodeKind::BranchSummary,
                summary: format!("[branch: {}]", first_line_preview(s, 72)),
                label: None,
            }]
        }
        "model_change" => {
            let prov = val.get("provider").and_then(|v| v.as_str()).unwrap_or("");
            let id = val
                .get("modelId")
                .or_else(|| val.get("model_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            vec![TreeNode {
                id: entry_id.to_owned(),
                entry_id: entry_id.to_owned(),
                parent_id,
                kind: TreeNodeKind::ModelChange,
                summary: format!("[model: {prov}/{id}]"),
                label: None,
            }]
        }
        "thinking_level_change" | "service_tier_change" | "agent_change" | "mode_change" => {
            vec![TreeNode {
                id: entry_id.to_owned(),
                entry_id: entry_id.to_owned(),
                parent_id,
                kind: TreeNodeKind::SetupChange,
                summary: format!("[{}]", ty.replace('_', " ")),
                label: None,
            }]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{jump_branch, TreeFilter};
    #[test]
    fn journal_keeps_branch_geometry_and_action_ids() {
        let tree = parse(br#"not json
{"type":"message","id":"u","role":"user","content":"hi"}
{"type":"message","id":"a","parentId":"u","role":"assistant","content":[{"type":"toolCall"},{"type":"tool_call"},{"type":"text","text":"ok"}]}
{"type":"message","id":"r","parent_id":"a","role":"toolResult"}
{"type":"message","id":"b","parentId":"r","role":"user","content":"B"}
{"type":"message","id":"c","parentId":"r","role":"user","content":"C"}
{"type":"label","target_id":"c","label":"saved"}
"#.as_slice()).unwrap();
        assert_eq!(tree.children[&Some("a#txt".into())], ["b", "c"]);
        for id in ["a", "a#tc1", "a#txt"] {
            assert_eq!(tree.nodes[id].entry_id, "a");
        }
        let mut rows = tree.flatten(&Default::default(), None, TreeFilter::NoTools, "");
        assert_eq!(rows[3].label.as_deref(), Some("saved"));
        for row in &mut rows {
            row.prefix.clear();
        }
        assert_eq!(jump_branch(&rows, 1, true), 2);
        assert_eq!(jump_branch(&rows, 3, false), 2);
        assert!(parse(&b""[..]).is_none());
    }
}
