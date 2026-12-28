//! Pi / OMP-style session tree loader and bottom-anchored tree renderer.
//!
//! Expands tool calls into individual scannable rows (`[edit: path]`,
//! `[bash: cmd]`, `[read: path:1-40]`, `[grep: pat]`), preserves real branch
//! geometry (`├─`, `└─`, `│`), supports Pi's filter shortcuts (`Ctrl+D`
//! default, `Ctrl+U` user, `Ctrl+T` no-tools, `Ctrl+A` all), and renders as a
//! full-width panel expanding upward from the bottom rather than a floating
//! box in the middle of the screen.

use std::collections::{HashMap, HashSet};
mod journal;

use axome_protocol::chat::{
    ChatBackend, ChatBlock, ChatCompactionReason, ChatEntry, ChatEntryBody, ChatPart,
};
use ratatui::text::{Line, Span};
use serde_json::Value;

use crate::composer::fuzzy_score;
use crate::state::backend_label;
use crate::theme::{join_left_right, pad_line, truncate_line, Palette, Surface};
use crate::transcript::first_line_preview;

/// Semantic kind of one row in the session tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeNodeKind {
    User,
    Assistant,
    ToolCall,
    Compaction,
    BranchSummary,
    ModelChange,
    SetupChange,
}

/// One node in the session tree.
/// Note: an assistant entry with multiple tool calls expands into sibling
/// child-display rows referencing the same navigable `entry_id`, matching Pi.
#[derive(Debug, Clone)]
pub struct TreeNode {
    pub id: String,
    /// Underlying Axo journal entry ID passed to `chat_navigate` / `chat_fork`.
    pub entry_id: String,
    pub parent_id: Option<String>,
    pub kind: TreeNodeKind,
    pub summary: String,
    pub label: Option<String>,
}

/// Complete session tree across all branches.
#[derive(Debug, Clone, Default)]
pub struct SessionTree {
    pub nodes: HashMap<String, TreeNode>,
    pub children: HashMap<Option<String>, Vec<String>>,
    pub order: Vec<String>,
}

/// Pi-style tree filters (`Ctrl+D` / `Ctrl+U` / `Ctrl+T` / `Ctrl+A`, `Tab` cycle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TreeFilter {
    /// User, assistant, tool calls, compactions, branch summaries (matches Pi).
    #[default]
    Default,
    /// User messages & branch points only (`Ctrl+U`).
    UserOnly,
    /// Conversation text without tool call rows (`Ctrl+T`).
    NoTools,
    /// Every journal entry including model/setup changes (`Ctrl+A`).
    All,
}

impl TreeFilter {
    pub fn next(self) -> Self {
        match self {
            Self::Default => Self::UserOnly,
            Self::UserOnly => Self::NoTools,
            Self::NoTools => Self::All,
            Self::All => Self::Default,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::UserOnly => "user",
            Self::NoTools => "no-tools",
            Self::All => "all",
        }
    }
}

/// One flattened scannable row in the Session Tree.
#[derive(Debug, Clone)]
pub struct TreeRow {
    pub entry_id: String,
    pub prefix: String,
    pub kind: TreeNodeKind,
    pub summary: String,
    pub label: Option<String>,
    pub on_active_branch: bool,
    pub is_active_leaf: bool,
    pub is_branch_point: bool,
    pub branch_jump: bool,
}

impl SessionTree {
    /// Fallback linear tree from live `ChatEntry` list when no JSONL file is on disk yet.
    pub fn from_active_entries(entries: &[ChatEntry]) -> Self {
        let mut tree = Self::default();
        let mut prev: Option<String> = None;
        let mut i = 0;
        while i < entries.len() {
            let entry = &entries[i];
            if let (
                ChatEntryBody::Compaction {
                    reason: Some(ChatCompactionReason::BackendSwitch),
                    ..
                },
                Some(
                    next @ ChatEntry {
                        body:
                            ChatEntryBody::BackendChange {
                                to, seeded: true, ..
                            },
                        ..
                    },
                ),
            ) = (&entry.body, entries.get(i + 1))
            {
                let node = TreeNode {
                    id: next.id.clone(),
                    entry_id: next.id.clone(),
                    parent_id: prev,
                    kind: TreeNodeKind::Compaction,
                    summary: backend_change_summary(to, true),
                    label: None,
                };
                prev = Some(node.id.clone());
                tree.push_node(node);
                i += 2;
                continue;
            }
            let expanded = expand_chat_entry(entry, prev.clone());
            for node in expanded {
                prev = Some(node.id.clone());
                tree.push_node(node);
            }
            i += 1;
        }
        tree
    }

    fn push_node(&mut self, node: TreeNode) {
        let id = node.id.clone();
        let parent = node.parent_id.clone();
        self.children.entry(parent).or_default().push(id.clone());
        self.order.push(id.clone());
        self.nodes.insert(id, node);
    }

    pub fn flatten(
        &self,
        active_ids: &HashSet<String>,
        active_leaf: Option<&str>,
        filter: TreeFilter,
        query: &str,
    ) -> Vec<TreeRow> {
        let mut visible_children: HashMap<Option<String>, Vec<String>> = HashMap::new();
        let mut visible_ids: HashSet<String> = HashSet::new();

        for id in &self.order {
            let Some(node) = self.nodes.get(id) else {
                continue;
            };
            let is_branch = self
                .children
                .get(&Some(id.clone()))
                .is_some_and(|v| v.len() > 1);
            let keep = match filter {
                TreeFilter::All => true,
                TreeFilter::Default => {
                    matches!(
                        node.kind,
                        TreeNodeKind::User
                            | TreeNodeKind::Assistant
                            | TreeNodeKind::ToolCall
                            | TreeNodeKind::Compaction
                            | TreeNodeKind::BranchSummary
                    ) || is_branch
                        || node.label.is_some()
                }
                TreeFilter::NoTools => {
                    matches!(
                        node.kind,
                        TreeNodeKind::User
                            | TreeNodeKind::Assistant
                            | TreeNodeKind::Compaction
                            | TreeNodeKind::BranchSummary
                    ) || is_branch
                        || node.label.is_some()
                }
                TreeFilter::UserOnly => {
                    node.kind == TreeNodeKind::User || is_branch || node.label.is_some()
                }
            };
            if keep {
                visible_ids.insert(id.clone());
            }
        }

        for id in &self.order {
            if !visible_ids.contains(id) {
                continue;
            }
            let mut cursor = self.nodes.get(id).and_then(|n| n.parent_id.clone());
            while let Some(pid) = cursor.as_ref() {
                if visible_ids.contains(pid) {
                    break;
                }
                cursor = self.nodes.get(pid).and_then(|n| n.parent_id.clone());
            }
            visible_children.entry(cursor).or_default().push(id.clone());
        }

        let mut rows = Vec::new();
        let roots = visible_children
            .get(&None)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let root_count = roots.len();
        for (idx, root_id) in roots.iter().enumerate() {
            let is_last = idx + 1 == root_count;
            let mut guides = Vec::new();
            self.walk(
                root_id,
                &visible_children,
                active_ids,
                active_leaf,
                root_count > 1,
                is_last,
                &mut guides,
                &mut rows,
            );
        }

        let q = query.trim().to_lowercase();
        if !q.is_empty() {
            rows.retain(|r| {
                let hay = format!("{} {}", r.summary, r.label.as_deref().unwrap_or(""));
                fuzzy_score(&hay, &q).is_some()
            });
        }
        rows
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        id: &str,
        children_map: &HashMap<Option<String>, Vec<String>>,
        active_ids: &HashSet<String>,
        active_leaf: Option<&str>,
        branched_here: bool,
        is_last: bool,
        guides: &mut Vec<bool>,
        out: &mut Vec<TreeRow>,
    ) {
        let Some(node) = self.nodes.get(id) else {
            return;
        };
        let mut prefix = String::new();
        for &has_more in guides.iter() {
            prefix.push_str(if has_more { "│ " } else { "  " });
        }
        if branched_here {
            prefix.push_str(if is_last { "└─" } else { "├─" });
        } else if !guides.is_empty() {
            prefix.push_str("│ ");
        }

        let kids = children_map
            .get(&Some(id.to_owned()))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let is_branch_point = kids.len() > 1;
        let is_active_leaf = active_leaf == Some(node.entry_id.as_str())
            && !kids.iter().any(|k| {
                self.nodes
                    .get(k)
                    .is_some_and(|kn| kn.entry_id == node.entry_id)
            });

        out.push(TreeRow {
            entry_id: node.entry_id.clone(),
            prefix,
            kind: node.kind,
            summary: node.summary.clone(),
            label: node.label.clone(),
            on_active_branch: active_ids.contains(&node.entry_id),
            is_active_leaf,
            is_branch_point,
            branch_jump: branched_here || is_branch_point,
        });

        let multi = kids.len() > 1;
        if branched_here {
            guides.push(!is_last);
        }
        for (i, child_id) in kids.iter().enumerate() {
            let child_last = i + 1 == kids.len();
            self.walk(
                child_id,
                children_map,
                active_ids,
                active_leaf,
                multi,
                child_last,
                guides,
                out,
            );
        }
        if branched_here {
            guides.pop();
        }
    }
}

/// Builds Pi's full-width Session Tree expanding upward from the bottom area
/// (right above the bottom status footer, never floating in the middle!).
/// Returns `(top_row, sheet_lines)`.
pub fn render_bottom_tree_sheet(
    rows: &[TreeRow],
    selected: usize,
    filter: TreeFilter,
    query: &str,
    can_navigate: bool,
    can_fork: bool,
    palette: &Palette,
    width: usize,
    bottom_row_exclusive: usize,
) -> Option<(usize, Vec<Line<'static>>)> {
    if bottom_row_exclusive < 7 || width < 24 {
        return None;
    }
    // Expand upward from the bottom, taking up to 78% of viewport height (min 8).
    let max_sheet_h = ((bottom_row_exclusive * 78) / 100)
        .max(8)
        .min(bottom_row_exclusive.saturating_sub(1));
    let desired_list = rows.len().max(1);
    // Overhead: top rule + title/keys + search + rule + (list) + counter + bottom rule = 6 rows.
    let sheet_h = (desired_list + 6).min(max_sheet_h);
    let top = bottom_row_exclusive.saturating_sub(sheet_h);
    let list_h = sheet_h.saturating_sub(6).max(1);
    let sel = selected.min(rows.len().saturating_sub(1));

    let mut lines = Vec::with_capacity(sheet_h);
    let rule_ch = if palette.caps.unicode { "─" } else { "-" };
    // Top subtle accent divider.
    lines.push(palette.surface_line(
        Line::from(palette.border_focus(rule_ch.repeat(width))),
        Surface::Status,
        width,
    ));

    // Title + filter badge + compact Pi-style shortcut legend.
    let mut hints = vec!["↑/↓ move", "←/→ page", "ctrl+←/→ branch"];
    if can_navigate {
        hints.push("enter jump");
    }
    if can_fork {
        hints.push("f fork");
    }
    hints.push("ctrl+d/u/t/a filter");
    let title_l = Line::from(vec![
        Span::raw(" "),
        palette.bright("Session Tree"),
        Span::raw("  "),
        palette.muted(hints.join(" · ")),
    ]);
    let filter_r = Line::from(vec![
        palette.chip(format!(" {} ", filter.label())),
        Span::raw(" "),
    ]);
    lines.push(palette.surface_line(
        join_left_right(title_l, filter_r, width),
        Surface::Status,
        width,
    ));

    // Search bar.
    let search_line = Line::from(vec![
        Span::raw(" "),
        palette.dim("Type to search:"),
        Span::raw(" "),
        palette.bright(query),
        Span::raw("█"),
    ]);
    lines.push(palette.surface_line(search_line, Surface::Status, width));
    lines.push(palette.surface_line(palette.divider(width), Surface::Modal, width));

    // Scrollable tree rows anchored so selection stays visible with breathing room.
    let scroll_top = if sel >= list_h { sel + 1 - list_h } else { 0 };
    let inner_w = width.saturating_sub(2);
    if rows.is_empty() {
        lines.push(palette.surface_line(
            Line::from(vec![
                Span::raw("  "),
                palette.muted("(no matching entries)"),
            ]),
            Surface::Modal,
            width,
        ));
    } else {
        for (idx, row) in rows.iter().enumerate().skip(scroll_top).take(list_h) {
            let is_sel = idx == sel;
            let cursor_g = if is_sel { ">" } else { " " };
            let dot = if row.is_active_leaf {
                palette.ok("◉")
            } else if row.on_active_branch {
                palette.dim("·")
            } else {
                palette.muted("○")
            };

            let mut spans = vec![
                Span::raw(format!("{cursor_g} ")),
                palette.muted(row.prefix.as_str()),
                dot,
                Span::raw(" "),
            ];

            match row.kind {
                TreeNodeKind::User => {
                    spans.push(palette.accent("user:"));
                    spans.push(Span::raw(" "));
                    spans.push(palette.bright(row.summary.as_str()));
                }
                TreeNodeKind::Assistant => {
                    spans.push(palette.ok("assistant:"));
                    spans.push(Span::raw(" "));
                    spans.push(palette.bright(row.summary.as_str()));
                }
                TreeNodeKind::ToolCall => spans.push(palette.dim(row.summary.as_str())),
                TreeNodeKind::Compaction => spans.push(palette.warn(row.summary.as_str())),
                TreeNodeKind::BranchSummary => spans.push(palette.violet(row.summary.as_str())),
                TreeNodeKind::ModelChange => spans.push(palette.accent_soft(row.summary.as_str())),
                TreeNodeKind::SetupChange => spans.push(palette.muted(row.summary.as_str())),
            }

            if let Some(l) = row.label.as_deref() {
                spans.push(Span::raw(" "));
                spans.push(palette.keyword_chip(format!(" {l} ")));
            }
            if row.is_branch_point {
                spans.push(Span::raw(" "));
                spans.push(palette.warn("⑂"));
            }

            let clipped = truncate_line(Line::from(spans), inner_w, Some("…"));
            let mut full = vec![Span::raw(" ")];
            if is_sel {
                full.extend(pad_line(clipped, inner_w).spans);
                lines.push(palette.selected_line(Line::from(full), width));
            } else {
                full.extend(clipped.spans);
                lines.push(palette.surface_line(Line::from(full), Surface::Modal, width));
            }
        }
    }
    while lines.len() + 2 < sheet_h {
        lines.push(palette.surface_line(Line::default(), Surface::Modal, width));
    }

    // Bottom counter line `(current/total)` matching Pi.
    let counter = if rows.is_empty() {
        "  (0/0)".to_owned()
    } else {
        format!("  ({}/{})", sel + 1, rows.len())
    };
    let right_hint = Line::from(vec![palette.muted("esc close"), Span::raw(" ")]);
    lines.push(palette.surface_line(
        join_left_right(Line::from(palette.muted(counter)), right_hint, width),
        Surface::Modal,
        width,
    ));
    lines.push(palette.surface_line(
        Line::from(palette.border(rule_ch.repeat(width))),
        Surface::Modal,
        width,
    ));

    Some((top, lines))
}

/// Jumps to the previous or next branch point / off-branch sibling in `rows`.
pub fn jump_branch(rows: &[TreeRow], selected: usize, forward: bool) -> usize {
    if rows.is_empty() {
        return 0;
    }
    if forward {
        for (i, r) in rows.iter().enumerate().skip(selected + 1) {
            if r.branch_jump {
                return i;
            }
        }
        rows.len() - 1
    } else {
        for i in (0..selected.min(rows.len())).rev() {
            let r = &rows[i];
            if r.branch_jump {
                return i;
            }
        }
        0
    }
}

fn format_tool_bracket(name: &str, args: &Value) -> String {
    let pick = |k: &str| args.get(k).and_then(|v| v.as_str());
    match name {
        "read" => {
            let path = pick("path").unwrap_or("");
            let range = match (
                args.get("offset")
                    .or_else(|| args.get("start_line"))
                    .and_then(|v| v.as_u64()),
                args.get("limit")
                    .or_else(|| args.get("end_line"))
                    .and_then(|v| v.as_u64()),
            ) {
                (Some(s), Some(l)) => format!(":{s}-{}", s + l),
                (Some(s), None) => format!(":{s}"),
                _ => String::new(),
            };
            format!("[read: {path}{range}]")
        }
        "edit" | "write" => {
            let path = pick("path").unwrap_or("");
            format!("[{name}: {path}]")
        }
        "bash" => {
            let cmd = first_line_preview(pick("command").unwrap_or(""), 76);
            format!("[bash: {cmd}]")
        }
        "grep" => {
            let pat = first_line_preview(pick("pattern").unwrap_or(""), 36);
            let path = pick("path").map(|p| format!(" in {p}")).unwrap_or_default();
            format!("[grep: /{pat}/{path}]")
        }
        "find" => {
            let pat = pick("pattern").or_else(|| pick("glob")).unwrap_or("*");
            let path = pick("path").map(|p| format!(" in {p}")).unwrap_or_default();
            format!("[find: \"{pat}\"{path}]")
        }
        _ => {
            let compact = serde_json::to_string(args).unwrap_or_default();
            let preview = first_line_preview(&compact, 72);
            format!("[{name}: {preview}]")
        }
    }
}

struct AssistantRows<'a> {
    entry: &'a str,
    parent: Option<String>,
    nodes: Vec<TreeNode>,
    prose: String,
}
impl<'a> AssistantRows<'a> {
    fn new(entry: &'a str, parent: Option<String>) -> Self {
        Self {
            entry,
            parent,
            nodes: Vec::new(),
            prose: String::new(),
        }
    }
    fn tool(&mut self, name: &str, args: &Value) {
        let id = if self.nodes.is_empty() {
            self.entry.to_owned()
        } else {
            format!("{}#tc{}", self.entry, self.nodes.len())
        };
        self.nodes.push(TreeNode {
            parent_id: self.parent.replace(id.clone()),
            id,
            entry_id: self.entry.to_owned(),
            kind: TreeNodeKind::ToolCall,
            summary: format_tool_bracket(name, args),
            label: None,
        });
    }
    fn text(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if !self.prose.is_empty() {
            self.prose.push(' ');
        }
        self.prose.push_str(text);
    }
    fn finish(mut self) -> Vec<TreeNode> {
        if !self.prose.is_empty() {
            let id = if self.nodes.is_empty() {
                self.entry.to_owned()
            } else {
                format!("{}#txt", self.entry)
            };
            self.nodes.push(TreeNode {
                id,
                parent_id: self.parent,
                entry_id: self.entry.to_owned(),
                kind: TreeNodeKind::Assistant,
                summary: first_line_preview(&self.prose, 110),
                label: None,
            });
        }
        self.nodes
    }
}

fn expand_chat_entry(entry: &ChatEntry, parent_id: Option<String>) -> Vec<TreeNode> {
    match &entry.body {
        ChatEntryBody::User { parts, .. } => {
            let text: String = parts
                .iter()
                .map(|p| match p {
                    ChatPart::Text { text } | ChatPart::Paste { text } => text.clone(),
                    ChatPart::File { path } => format!("@{path}"),
                    ChatPart::Content { name, .. } => format!("[{name}]"),
                    ChatPart::Saved { url, .. } => url.clone(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            vec![TreeNode {
                id: entry.id.clone(),
                entry_id: entry.id.clone(),
                parent_id,
                kind: TreeNodeKind::User,
                summary: first_line_preview(&text, 96),
                label: None,
            }]
        }
        ChatEntryBody::Assistant { blocks, .. } => {
            let mut rows = AssistantRows::new(&entry.id, parent_id);
            for b in blocks {
                match b {
                    ChatBlock::ToolCall {
                        name, arguments, ..
                    } => rows.tool(name, arguments),
                    ChatBlock::Text { text } => rows.text(text),
                    _ => {}
                }
            }
            rows.finish()
        }
        ChatEntryBody::Compaction {
            tokens_before,
            reason,
            ..
        } => vec![TreeNode {
            id: entry.id.clone(),
            entry_id: entry.id.clone(),
            parent_id,
            kind: TreeNodeKind::Compaction,
            summary: compaction_summary(*tokens_before, *reason),
            label: None,
        }],
        ChatEntryBody::BackendChange { to, seeded, .. } => vec![TreeNode {
            id: entry.id.clone(),
            entry_id: entry.id.clone(),
            parent_id,
            kind: TreeNodeKind::Compaction,
            summary: backend_change_summary(to, *seeded),
            label: None,
        }],
        ChatEntryBody::BranchSummary { summary } => vec![TreeNode {
            id: entry.id.clone(),
            entry_id: entry.id.clone(),
            parent_id,
            kind: TreeNodeKind::BranchSummary,
            summary: format!("[branch: {}]", first_line_preview(summary, 72)),
            label: None,
        }],
        _ => Vec::new(),
    }
}

pub(super) fn compaction_summary(
    tokens_before: u64,
    reason: Option<ChatCompactionReason>,
) -> String {
    match reason {
        Some(ChatCompactionReason::Fork) => "[forked into a fresh session]".to_owned(),
        Some(ChatCompactionReason::BackendSwitch) => "[switched provider]".to_owned(),
        _ if tokens_before > 0 => format!("[compaction: {}k tokens]", tokens_before / 1000),
        _ => "[compaction]".to_owned(),
    }
}

pub(super) fn backend_change_summary(to: &ChatBackend, seeded: bool) -> String {
    let target = backend_label(to);
    if seeded {
        format!("[switched to {target} · seeded]")
    } else {
        format!("[switched to {target}]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flattens_branched_tree_with_connectors_and_active_markers() {
        let mut tree = SessionTree::default();
        tree.push_node(TreeNode {
            id: "u1".into(),
            entry_id: "u1".into(),
            parent_id: None,
            kind: TreeNodeKind::User,
            summary: "root prompt".into(),
            label: None,
        });
        tree.push_node(TreeNode {
            id: "a1".into(),
            entry_id: "a1".into(),
            parent_id: Some("u1".into()),
            kind: TreeNodeKind::ToolCall,
            summary: "[edit: src/main.rs]".into(),
            label: None,
        });
        tree.push_node(TreeNode {
            id: "a2".into(),
            entry_id: "a2".into(),
            parent_id: Some("u1".into()),
            kind: TreeNodeKind::Assistant,
            summary: "Applied edits".into(),
            label: Some("kept".into()),
        });

        let active: HashSet<String> = ["u1".into(), "a2".into()].into_iter().collect();
        let rows = tree.flatten(&active, Some("a2"), TreeFilter::Default, "");
        assert_eq!(rows.len(), 3);
        assert!(rows[0].is_branch_point);
        assert_eq!(rows[1].prefix, "├─");
        assert!(!rows[1].on_active_branch);
        assert_eq!(rows[2].prefix, "└─");
        assert!(rows[2].on_active_branch);
        assert!(rows[2].is_active_leaf);
        assert_eq!(rows[2].label.as_deref(), Some("kept"));

        // NoTools filter hides ToolCall row cleanly.
        let no_tools = tree.flatten(&active, Some("a2"), TreeFilter::NoTools, "");
        assert_eq!(no_tools.len(), 2);
    }

    #[test]
    fn active_entries_coalesce_seeded_backend_switch_and_anchor_to_backend_change() {
        let user = |id: &str| ChatEntry {
            id: id.into(),
            timestamp: String::new(),
            body: ChatEntryBody::User {
                parts: vec![ChatPart::Text { text: id.into() }],
                anchor: None,
                siblings: vec![],
                from: None,
                keywords: vec![],
                request_id: None,
            },
        };
        let entries = vec![
            user("u1"),
            ChatEntry {
                id: "bc0".into(),
                timestamp: String::new(),
                body: ChatEntryBody::BackendChange {
                    from: ChatBackend::Native,
                    to: ChatBackend::Driven,
                    seeded: false,
                },
            },
            ChatEntry {
                id: "c1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Compaction {
                    summary: "seed".into(),
                    tokens_before: 3000,
                    reason: Some(ChatCompactionReason::BackendSwitch),
                },
            },
            ChatEntry {
                id: "bc1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::BackendChange {
                    from: ChatBackend::Driven,
                    to: ChatBackend::Driver {
                        driver: "agy".into(),
                    },
                    seeded: true,
                },
            },
            user("u2"),
        ];

        let tree = SessionTree::from_active_entries(&entries);
        assert_eq!(tree.order, ["u1", "bc0", "bc1", "u2"]);
        assert!(!tree.nodes.contains_key("c1"));
        assert_eq!(tree.nodes["bc0"].parent_id.as_deref(), Some("u1"));
        assert_eq!(tree.nodes["bc0"].summary, "[switched to driven]");
        assert_eq!(tree.nodes["bc1"].parent_id.as_deref(), Some("bc0"));
        assert_eq!(tree.nodes["bc1"].entry_id, "bc1");
        assert_eq!(tree.nodes["bc1"].summary, "[switched to agy · seeded]");
        assert_eq!(tree.nodes["u2"].parent_id.as_deref(), Some("bc1"));
    }
}
