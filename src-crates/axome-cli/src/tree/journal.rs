//! Maps the persisted journal records onto display nodes.

use super::{
    backend_change_summary, compaction_summary, first_line_preview, AssistantRows, SessionTree,
    TreeNode, TreeNodeKind,
};
use axome_protocol::chat::{
    ChatCompactionReason, ChatTreeAssistantBlock, ChatTreeJournal, ChatTreeRecord,
    ChatTreeRecordKind,
};
use std::collections::{HashMap, HashSet};

impl SessionTree {
    /// Display tree for a persisted journal; `None` when it yields no rows.
    pub fn from_journal(journal: ChatTreeJournal) -> Option<Self> {
        let labeled: HashSet<&str> = journal
            .labels
            .iter()
            .map(|(target, _)| target.as_str())
            .collect();
        let mut children: HashMap<&str, (usize, Option<&ChatTreeRecordKind>)> = HashMap::new();
        for rec in &journal.records {
            if let Some(pid) = rec.parent_id.as_deref() {
                let entry = children.entry(pid).or_insert((0, None));
                entry.0 += 1;
                entry.1 = if entry.0 == 1 { Some(&rec.kind) } else { None };
            }
        }
        let suppressed: HashSet<String> = journal
            .records
            .iter()
            .filter(|rec| {
                matches!(
                    rec.kind,
                    ChatTreeRecordKind::Compaction {
                        reason: Some(ChatCompactionReason::BackendSwitch),
                        ..
                    }
                ) && !labeled.contains(rec.id.as_str())
                    && matches!(
                        children.get(rec.id.as_str()),
                        Some((
                            1,
                            Some(ChatTreeRecordKind::BackendChange { seeded: true, .. })
                        ))
                    )
            })
            .map(|rec| rec.id.clone())
            .collect();

        let mut tree = Self::default();
        // Maps raw journal entry ID -> the tail display-node ID produced for it
        // (so children of an assistant entry attach after its expanded tool rows,
        // and skipped or coalesced entries preserve their parent link including `None`).
        let mut tail_of: HashMap<String, Option<String>> = HashMap::new();
        for ChatTreeRecord {
            id,
            parent_id,
            kind,
        } in journal.records
        {
            let mapped_parent = parent_id.as_ref().and_then(|p| match tail_of.get(p) {
                Some(mapped) => mapped.clone(),
                None => Some(p.clone()),
            });
            if suppressed.contains(&id) {
                tail_of.insert(id, mapped_parent);
                continue;
            }
            let nodes = expand_record(&id, mapped_parent.clone(), kind);
            let Some(last) = nodes.last() else {
                // Keep the parent chain intact across skipped entries (e.g. tool results).
                tail_of.insert(id, mapped_parent);
                continue;
            };
            tail_of.insert(id, Some(last.id.clone()));
            for node in nodes {
                tree.push_node(node);
            }
        }
        for (target, label) in journal.labels {
            if let Some(node) = tree.nodes.get_mut(&target) {
                node.label = Some(label);
            }
        }
        (!tree.nodes.is_empty()).then_some(tree)
    }
}

fn expand_record(
    entry_id: &str,
    parent_id: Option<String>,
    kind: ChatTreeRecordKind,
) -> Vec<TreeNode> {
    let node = |kind, summary| {
        vec![TreeNode {
            id: entry_id.to_owned(),
            entry_id: entry_id.to_owned(),
            parent_id: parent_id.clone(),
            kind,
            summary,
            label: None,
        }]
    };
    match kind {
        ChatTreeRecordKind::Skipped => Vec::new(),
        ChatTreeRecordKind::User { text } => {
            node(TreeNodeKind::User, first_line_preview(&text, 96))
        }
        ChatTreeRecordKind::Assistant { blocks } => {
            let mut rows = AssistantRows::new(entry_id, parent_id.clone());
            for block in blocks {
                match block {
                    ChatTreeAssistantBlock::Tool { name, arguments } => {
                        rows.tool(&name, &arguments)
                    }
                    ChatTreeAssistantBlock::Text(text) => rows.text(&text),
                }
            }
            rows.finish()
        }
        ChatTreeRecordKind::Compaction {
            tokens_before,
            reason,
        } => node(
            TreeNodeKind::Compaction,
            compaction_summary(tokens_before, reason),
        ),
        ChatTreeRecordKind::BackendChange { to, seeded, .. } => node(
            TreeNodeKind::Compaction,
            backend_change_summary(&to, seeded),
        ),
        ChatTreeRecordKind::BranchSummary { summary } => node(
            TreeNodeKind::BranchSummary,
            format!("[branch: {}]", first_line_preview(&summary, 72)),
        ),
        ChatTreeRecordKind::ModelChange { provider, model_id } => node(
            TreeNodeKind::ModelChange,
            format!("[model: {provider}/{model_id}]"),
        ),
        ChatTreeRecordKind::SetupChange { kind } => node(
            TreeNodeKind::SetupChange,
            format!("[{}]", kind.replace('_', " ")),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{jump_branch, TreeFilter};

    fn record(id: &str, parent: Option<&str>, kind: ChatTreeRecordKind) -> ChatTreeRecord {
        ChatTreeRecord {
            id: id.into(),
            parent_id: parent.map(Into::into),
            kind,
        }
    }

    #[test]
    fn journal_keeps_branch_geometry_and_action_ids() {
        let tool = || ChatTreeAssistantBlock::Tool {
            name: "tool".into(),
            arguments: serde_json::Value::Null,
        };
        let user = |text: &str| ChatTreeRecordKind::User { text: text.into() };
        let tree = SessionTree::from_journal(ChatTreeJournal {
            records: vec![
                record("u", None, user("hi")),
                record(
                    "a",
                    Some("u"),
                    ChatTreeRecordKind::Assistant {
                        blocks: vec![tool(), tool(), ChatTreeAssistantBlock::Text("ok".into())],
                    },
                ),
                record("r", Some("a"), ChatTreeRecordKind::Skipped),
                record("b", Some("r"), user("B")),
                record("c", Some("r"), user("C")),
            ],
            labels: vec![("c".into(), "saved".into())],
        })
        .unwrap();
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
        assert!(SessionTree::from_journal(ChatTreeJournal::default()).is_none());
    }

    #[test]
    fn journal_coalesces_only_unlabeled_single_child_seeded_switches() {
        use axome_protocol::chat::ChatBackend;

        let switch_compaction = || ChatTreeRecordKind::Compaction {
            tokens_before: 4000,
            reason: Some(ChatCompactionReason::BackendSwitch),
        };
        let backend_change = |driver: &str, seeded: bool| ChatTreeRecordKind::BackendChange {
            from: ChatBackend::Native,
            to: ChatBackend::Driver {
                driver: driver.into(),
            },
            seeded,
        };
        let user = |text: &str| ChatTreeRecordKind::User { text: text.into() };

        // 1. Canonical unlabeled single-child pair reattaches BackendChange to grandparent.
        let tree = SessionTree::from_journal(ChatTreeJournal {
            records: vec![
                record("u1", None, user("start")),
                record("c1", Some("u1"), switch_compaction()),
                record("bc1", Some("c1"), backend_change("agy", true)),
                record("u2", Some("bc1"), user("after")),
            ],
            labels: vec![],
        })
        .unwrap();
        assert_eq!(tree.order, ["u1", "bc1", "u2"]);
        assert!(!tree.nodes.contains_key("c1"));
        assert_eq!(tree.nodes["bc1"].parent_id.as_deref(), Some("u1"));
        assert_eq!(tree.nodes["bc1"].entry_id, "bc1");
        assert_eq!(tree.nodes["bc1"].summary, "[switched to agy · seeded]");
        assert_eq!(tree.children[&Some("u1".into())], ["bc1"]);
        assert_eq!(tree.nodes["u2"].parent_id.as_deref(), Some("bc1"));

        // 2. Root suppressed compaction promotes BackendChange to root cleanly.
        let root_tree = SessionTree::from_journal(ChatTreeJournal {
            records: vec![
                record("c0", None, switch_compaction()),
                record("bc0", Some("c0"), backend_change("agy", true)),
            ],
            labels: vec![],
        })
        .unwrap();
        assert_eq!(root_tree.order, ["bc0"]);
        assert_eq!(root_tree.nodes["bc0"].parent_id, None);
        assert_eq!(root_tree.children[&None], ["bc0"]);

        // 3. Labeled, branched, or unseeded compactions stay intact.
        let kept = SessionTree::from_journal(ChatTreeJournal {
            records: vec![
                record("c_lbl", None, switch_compaction()),
                record("bc_lbl", Some("c_lbl"), backend_change("agy", true)),
                record("c_br", None, switch_compaction()),
                record("bc_br", Some("c_br"), backend_change("agy", true)),
                record("u_br", Some("c_br"), user("alt")),
                record("c_uns", None, switch_compaction()),
                record("bc_uns", Some("c_uns"), backend_change("agy", false)),
            ],
            labels: vec![("c_lbl".into(), "checkpoint".into())],
        })
        .unwrap();
        assert!(kept.nodes.contains_key("c_lbl"));
        assert_eq!(kept.nodes["c_lbl"].label.as_deref(), Some("checkpoint"));
        assert_eq!(kept.nodes["c_lbl"].summary, "[switched provider]");
        assert_eq!(kept.nodes["bc_lbl"].parent_id.as_deref(), Some("c_lbl"));
        assert!(kept.nodes.contains_key("c_br"));
        assert_eq!(kept.children[&Some("c_br".into())], ["bc_br", "u_br"]);
        assert!(kept.nodes.contains_key("c_uns"));
        assert_eq!(kept.nodes["bc_uns"].parent_id.as_deref(), Some("c_uns"));
        assert_eq!(kept.nodes["bc_uns"].summary, "[switched to agy]");
    }
}
