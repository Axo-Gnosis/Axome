//! Maps core's persisted journal records onto display nodes.

use super::{first_line_preview, AssistantRows, SessionTree, TreeNode, TreeNodeKind};
use axome_core::{TreeAssistantBlock, TreeJournal, TreeRecord, TreeRecordKind};
use std::collections::HashMap;

impl SessionTree {
    /// Display tree for a persisted journal; `None` when it yields no rows.
    pub fn from_journal(journal: TreeJournal) -> Option<Self> {
        let mut tree = Self::default();
        // Maps raw journal entry ID -> the tail display-node ID produced for it
        // (so children of an assistant entry attach after its expanded tool rows).
        let mut tail_of: HashMap<String, String> = HashMap::new();
        for TreeRecord {
            id,
            parent_id,
            kind,
        } in journal.records
        {
            let mapped_parent = parent_id
                .as_ref()
                .map(|p| tail_of.get(p).cloned().unwrap_or_else(|| p.clone()));
            let nodes = expand_record(&id, mapped_parent.clone(), kind);
            let Some(last) = nodes.last() else {
                // Keep the parent chain intact across skipped entries (e.g. tool results).
                if let Some(parent) = mapped_parent {
                    tail_of.insert(id, parent);
                }
                continue;
            };
            tail_of.insert(id, last.id.clone());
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

fn expand_record(entry_id: &str, parent_id: Option<String>, kind: TreeRecordKind) -> Vec<TreeNode> {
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
        TreeRecordKind::Skipped => Vec::new(),
        TreeRecordKind::User { text } => node(TreeNodeKind::User, first_line_preview(&text, 96)),
        TreeRecordKind::Assistant { blocks } => {
            let mut rows = AssistantRows::new(entry_id, parent_id.clone());
            for block in blocks {
                match block {
                    TreeAssistantBlock::Tool { name, arguments } => rows.tool(&name, &arguments),
                    TreeAssistantBlock::Text(text) => rows.text(&text),
                }
            }
            rows.finish()
        }
        TreeRecordKind::Compaction { tokens_before } => node(
            TreeNodeKind::Compaction,
            if tokens_before > 0 {
                format!("[compaction: {}k tokens]", tokens_before / 1000)
            } else {
                "[compaction]".to_owned()
            },
        ),
        TreeRecordKind::BranchSummary { summary } => node(
            TreeNodeKind::BranchSummary,
            format!("[branch: {}]", first_line_preview(&summary, 72)),
        ),
        TreeRecordKind::ModelChange { provider, model_id } => node(
            TreeNodeKind::ModelChange,
            format!("[model: {provider}/{model_id}]"),
        ),
        TreeRecordKind::SetupChange { kind } => node(
            TreeNodeKind::SetupChange,
            format!("[{}]", kind.replace('_', " ")),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{jump_branch, TreeFilter};

    fn record(id: &str, parent: Option<&str>, kind: TreeRecordKind) -> TreeRecord {
        TreeRecord {
            id: id.into(),
            parent_id: parent.map(Into::into),
            kind,
        }
    }

    #[test]
    fn journal_keeps_branch_geometry_and_action_ids() {
        let tool = || TreeAssistantBlock::Tool {
            name: "tool".into(),
            arguments: serde_json::Value::Null,
        };
        let user = |text: &str| TreeRecordKind::User { text: text.into() };
        let tree = SessionTree::from_journal(TreeJournal {
            records: vec![
                record("u", None, user("hi")),
                record(
                    "a",
                    Some("u"),
                    TreeRecordKind::Assistant {
                        blocks: vec![tool(), tool(), TreeAssistantBlock::Text("ok".into())],
                    },
                ),
                record("r", Some("a"), TreeRecordKind::Skipped),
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
        assert!(SessionTree::from_journal(TreeJournal::default()).is_none());
    }
}
