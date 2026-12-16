//! Transcript projection: transforms [`ChatState`] into step-grouped,
//! syntax-highlighted Ratatui [`Line`]s using [`MarkdownRenderer`].

mod cards;

use std::collections::{HashMap, HashSet};

use axome_protocol::chat::{
    ChatBlock, ChatContent, ChatDeliverable, ChatEntry, ChatEntryBody, ChatMaintenance,
    ChatNestedCellState, ChatNotice, ChatPart, ChatRunOutcome, ChatSender, ChatState,
    ChatStopReason, ChatToolRun,
};
use ratatui::text::{Line, Span};

use crate::markdown::MarkdownRenderer;
use crate::state::{
    thinking_label, AppState, ClickTarget, FoldLevel, TranscriptAction, TurnAnchor,
};
use crate::theme::{join_spans, wrap_line, wrap_text, Palette};

pub use self::cards::{
    first_line_preview, format_duration_ms, format_tokens, render_markdown_indented,
    summarize_tool_call,
};
use self::cards::{
    format_answer_footer, format_exit, render_ask_card, render_changes_card, render_review_card,
    tool_result_extra,
};

/// Rendered transcript output plus layout anchors for navigation & mouse clicks.
pub struct RenderedTranscript {
    pub lines: Vec<Line<'static>>,
    pub turn_anchors: Vec<TurnAnchor>,
    pub click_targets: Vec<ClickTarget>,
}

/// Ensures exactly one blank line separates distinct transcript sections
/// without ever adding a leading blank line or consecutive blank lines.
fn ensure_gap(out: &mut Vec<Line<'static>>) {
    if out.last().is_some_and(|l| !l.spans.is_empty()) {
        out.push(Line::default());
    }
}

/// Renders the entire active chat transcript (or welcome screen if empty) at
/// `width` terminal columns.
pub fn render_transcript(
    state: &AppState,
    palette: &Palette,
    rich: &MarkdownRenderer,
    width: u16,
) -> RenderedTranscript {
    let w = usize::from(width.max(20));
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut turn_anchors = Vec::new();
    let mut click_targets = Vec::new();

    let Some(chat) = state.chat.as_ref() else {
        out.push(Line::default());
        out.push(Line::from(vec![
            Span::raw("  "),
            palette.accent("Loading Axome session…"),
        ]));
        return RenderedTranscript {
            lines: out,
            turn_anchors,
            click_targets,
        };
    };

    // Extension diagnostics banner above transcript (matches desktop Axome).
    if !chat.extension_diagnostics.is_empty() {
        out.push(Line::from(palette.warn(format!(
            "  ! {} extension diagnostic(s) - press Ctrl+E or open Exts drawer",
            chat.extension_diagnostics.len()
        ))));
        for diag in chat.extension_diagnostics.iter().take(3) {
            for line in wrap_text(&format!("    {diag}"), w.saturating_sub(2)) {
                out.push(Line::from(palette.dim(line)));
            }
        }
    }

    let has_conversation = chat.entries.iter().any(|e| {
        matches!(
            e.body,
            ChatEntryBody::User { .. }
                | ChatEntryBody::Assistant { .. }
                | ChatEntryBody::Notice { .. }
                | ChatEntryBody::Compaction { .. }
                | ChatEntryBody::BranchSummary { .. }
        )
    });
    if !has_conversation && chat.streaming.is_none() {
        render_welcome(state, chat, palette, w, &mut out);
    }

    // Index tool results by call_id so each tool call row pairs cleanly with its output.
    let mut results_by_call: HashMap<&str, &ChatEntry> = HashMap::new();
    for entry in &chat.entries {
        if let ChatEntryBody::ToolResult { call_id, .. } = &entry.body {
            results_by_call.insert(call_id.as_str(), entry);
        }
    }

    // Group entries into logical turns (each User entry starts a new turn).
    let turns = group_turns(&chat.entries);
    let total_turns = turns.len();
    let mut prev_footer_key: Option<(Option<String>, Option<String>, String, String)> = None;

    for (turn_idx, turn) in turns.iter().enumerate() {
        let is_latest = turn_idx + 1 == total_turns;

        // User message (if this turn started with one).
        if let Some(user_entry) = turn.user {
            ensure_gap(&mut out);
            let anchor = out.len();
            let is_selected = state.selected_turn.as_deref() == Some(user_entry.id.as_str());
            turn_anchors.push(TurnAnchor {
                turn_idx,
                line: anchor,
                user_entry_id: user_entry.id.clone(),
            });
            let has_changes = state.changes.as_ref().is_some_and(|c| {
                c.groups
                    .get(&format!("turn-{turn_idx}"))
                    .is_some_and(|f| !f.is_empty())
            });
            render_user_entry(user_entry, is_selected, has_changes, palette, w, &mut out);
        }

        // Collect work steps & final assistant text across all assistant entries in this turn.
        let summary = summarize_turn(turn);
        let default_folded = match state.fold_level {
            FoldLevel::Folded => !is_latest || !chat.live.running,
            FoldLevel::OpenSteps | FoldLevel::OpenAll => false,
        };
        let work_folded = if state.toggled_turns.contains(&turn_idx) {
            !default_folded
        } else {
            default_folded
        };
        let has_work_header = summary.tool_calls > 0 || summary.thought_blocks > 0;
        let work_indent = if has_work_header { 4 } else { 2 };

        // Summary header for finished work when there were tool calls or thoughts.
        if has_work_header {
            ensure_gap(&mut out);
            let line_idx = out.len();
            let caret = if work_folded { "▸" } else { "▾" };
            let dur = format_duration_ms(summary.duration_ms);
            let label = format!(
                "{caret} Worked for {dur} · {} step{} · {} tool call{}",
                summary.steps.max(1),
                if summary.steps.max(1) == 1 { "" } else { "s" },
                summary.tool_calls,
                if summary.tool_calls == 1 { "" } else { "s" },
            );
            out.push(Line::from(vec![Span::raw("  "), palette.dim(label)]));
            click_targets.push(ClickTarget {
                line_start: line_idx,
                line_end: line_idx + 1,
                action: TranscriptAction::ToggleTurn(turn_idx),
            });
        }

        // Render assistant entries, notices, and maintenance rules inside the turn.
        let last_assistant_idx = turn
            .items
            .iter()
            .rposition(|e| matches!(e.body, ChatEntryBody::Assistant { .. }));
        let turn_group_id = format!("turn-{turn_idx}");
        let turn_changes = state
            .changes
            .as_ref()
            .and_then(|c| c.groups.get(&turn_group_id))
            .filter(|f| !f.is_empty())
            .map(Vec::as_slice);
        let mut rendered_changes = false;
        let mut flush_turn_changes =
            |out: &mut Vec<Line<'static>>, click_targets: &mut Vec<ClickTarget>| {
                if rendered_changes {
                    return;
                }
                rendered_changes = true;
                let Some(files) = turn_changes else {
                    return;
                };
                if !has_work_header {
                    ensure_gap(out);
                }
                let default_open = state.fold_level == FoldLevel::OpenAll;
                let expanded = if state.toggled_changes.contains(&turn_group_id) {
                    !default_open
                } else {
                    default_open
                };
                render_changes_card(
                    &turn_group_id,
                    files,
                    &state.folder,
                    state.session_id(),
                    expanded,
                    palette,
                    w,
                    out,
                    click_targets,
                );
            };

        for (item_idx, entry) in turn.items.iter().enumerate() {
            match &entry.body {
                ChatEntryBody::Assistant {
                    blocks,
                    model,
                    service_tier,
                    thinking,
                    stop_reason,
                    error,
                    setup,
                    ..
                } => {
                    let is_final_assistant = Some(item_idx) == last_assistant_idx
                        && (!is_latest || chat.streaming.is_none());
                    render_assistant_blocks(
                        blocks,
                        &results_by_call,
                        &chat.live.tools,
                        &chat.live.nested_calls,
                        &chat.tool_origins,
                        &state.nested_calls,
                        &state.toggled_calls,
                        state.fold_level,
                        work_folded,
                        work_indent,
                        is_final_assistant,
                        palette,
                        rich,
                        w,
                        &mut out,
                        &mut click_targets,
                        &mut flush_turn_changes,
                    );

                    if is_final_assistant {
                        flush_turn_changes(&mut out, &mut click_targets);
                    }

                    if let Some(err) = error {
                        flush_turn_changes(&mut out, &mut click_targets);
                        ensure_gap(&mut out);
                        out.push(Line::from(vec![
                            Span::raw("  "),
                            palette.err(format!("Turn failed: {err}")),
                        ]));
                    } else if matches!(stop_reason, ChatStopReason::Length) {
                        flush_turn_changes(&mut out, &mut click_targets);
                        ensure_gap(&mut out);
                        out.push(Line::from(vec![
                            Span::raw("  "),
                            palette.warn("Reached output token limit."),
                        ]));
                    }

                    if is_final_assistant {
                        ensure_gap(&mut out);
                        let persona = setup.as_ref().and_then(|s| s.agent.clone());
                        let mode = setup.as_ref().and_then(|s| s.mode.clone());
                        let effort = thinking.map(thinking_label).unwrap_or("off").to_owned();
                        let footer = format_answer_footer(
                            persona.as_deref(),
                            mode.as_deref(),
                            model,
                            &effort,
                            *service_tier,
                            prev_footer_key.as_ref(),
                            palette,
                        );
                        prev_footer_key = Some((persona, mode, model.clone(), effort));
                        let mut spans = vec![Span::raw("  ")];
                        spans.extend(footer.spans);
                        out.push(Line::from(spans));
                    }
                }
                ChatEntryBody::Notice { notice } => {
                    let is_job_wake = matches!(notice, ChatNotice::JobWake { .. });
                    if is_job_wake && has_work_header && work_folded {
                        continue;
                    }
                    if !is_job_wake {
                        ensure_gap(&mut out);
                    }
                    let indent = if is_job_wake { work_indent } else { 2 };
                    render_notice(notice, palette, w, indent, &mut out);
                }
                ChatEntryBody::Compaction {
                    tokens_before,
                    summary,
                } => {
                    flush_turn_changes(&mut out, &mut click_targets);
                    ensure_gap(&mut out);
                    let label = format!(
                        "Compacted · {} tokens before",
                        format_tokens(*tokens_before)
                    );
                    out.push(palette.labeled_rule(&label, w));
                    if state.fold_level == FoldLevel::OpenAll && !summary.is_empty() {
                        render_markdown_indented(summary, rich, width, 4, &mut out);
                    }
                }
                ChatEntryBody::BranchSummary { summary } => {
                    flush_turn_changes(&mut out, &mut click_targets);
                    ensure_gap(&mut out);
                    out.push(palette.labeled_rule("Branch summary", w));
                    if state.fold_level == FoldLevel::OpenAll && !summary.is_empty() {
                        render_markdown_indented(summary, rich, width, 4, &mut out);
                    }
                }
                ChatEntryBody::ContextMoved { blocks } => {
                    flush_turn_changes(&mut out, &mut click_targets);
                    ensure_gap(&mut out);
                    out.push(
                        palette.labeled_rule(&format!("Moved {blocks} block(s) to artifact://"), w),
                    );
                }
                ChatEntryBody::RunEnd { outcome, reason } => {
                    flush_turn_changes(&mut out, &mut click_targets);
                    render_run_end(*outcome, reason.as_deref(), chat, palette, &mut out);
                }
                ChatEntryBody::ToolResult { .. }
                | ChatEntryBody::User { .. }
                | ChatEntryBody::AgentChange { .. }
                | ChatEntryBody::ModeChange { .. }
                | ChatEntryBody::ModelChange { .. }
                | ChatEntryBody::ThinkingChange { .. }
                | ChatEntryBody::ServiceTierChange { .. } => {}
            }
        }

        flush_turn_changes(&mut out, &mut click_targets);
    }

    // Live streaming assistant blocks (in progress).
    if let Some(streaming) = chat.streaming.as_ref() {
        ensure_gap(&mut out);
        let mut noop = |_: &mut Vec<Line<'static>>, _: &mut Vec<ClickTarget>| {};
        render_assistant_blocks(
            streaming,
            &results_by_call,
            &chat.live.tools,
            &chat.live.nested_calls,
            &chat.tool_origins,
            &state.nested_calls,
            &state.toggled_calls,
            state.fold_level,
            false,
            2,
            true,
            palette,
            rich,
            w,
            &mut out,
            &mut click_targets,
            &mut noop,
        );
    }

    // Active background/running tools without finalized results yet.
    if !chat.live.tools.is_empty() && chat.streaming.is_none() {
        ensure_gap(&mut out);
        for tool in &chat.live.tools {
            render_running_tool_row(
                tool,
                &chat.live.nested_calls,
                &chat.tool_origins,
                palette,
                w,
                &mut out,
            );
        }
    }

    // Maintenance rule outside a turn (Compacting / Shaking / Summarizing branch).
    if let Some(maint) = chat.live.maintenance {
        ensure_gap(&mut out);
        let label = match maint {
            ChatMaintenance::Compact => "Compacting…",
            ChatMaintenance::Shake => "Shaking context…",
            ChatMaintenance::BranchSummary => "Summarizing branch…",
        };
        out.push(palette.labeled_rule(label, w));
    }

    // Pending `ask` card directly in transcript.
    if let (Some(questions), Some(draft)) = (chat.live.questions.first(), state.ask_draft.as_ref())
    {
        ensure_gap(&mut out);
        let start = out.len();
        render_ask_card(
            questions,
            draft,
            state.focus == crate::state::Focus::AskCard,
            palette,
            rich,
            w,
            &mut out,
        );
        click_targets.push(ClickTarget {
            line_start: start,
            line_end: out.len(),
            action: TranscriptAction::FocusAsk,
        });
    }

    // Pending reviewed result / plan review card directly in transcript.
    if let (Some(review), Some(draft)) = (chat.live.reviews.first(), state.review_draft.as_ref()) {
        ensure_gap(&mut out);
        let start = out.len();
        render_review_card(
            review,
            draft,
            state.focus == crate::state::Focus::ReviewCard,
            palette,
            w,
            &mut out,
        );
        click_targets.push(ClickTarget {
            line_start: start,
            line_end: out.len(),
            action: if review.plan {
                TranscriptAction::OpenPlanDrawer
            } else {
                TranscriptAction::FocusReview
            },
        });
    }

    // Session-level files changed summary if per-turn groups didn't match.
    if let Some(changes) = state.changes.as_ref() {
        if !changes.session.is_empty() && changes.groups.is_empty() {
            ensure_gap(&mut out);
            let group_id = "session";
            let default_open = state.fold_level == FoldLevel::OpenAll;
            let expanded = if state.toggled_changes.contains(group_id) {
                !default_open
            } else {
                default_open
            };
            render_changes_card(
                group_id,
                &changes.session,
                &state.folder,
                state.session_id(),
                expanded,
                palette,
                w,
                &mut out,
                &mut click_targets,
            );
        }
    }

    while out.last().is_some_and(|l| l.spans.is_empty()) {
        out.pop();
    }

    RenderedTranscript {
        lines: out,
        turn_anchors,
        click_targets,
    }
}

/// Builds one `ChatChangeGroup` per turn containing work steps, scoped to the
/// root entries of that turn's tool/job work so `chat_changes` nets changes for
/// the exact range under `▸ Worked for ...`.
pub fn build_turn_change_groups(
    entries: &[ChatEntry],
) -> Vec<axome_protocol::chat::ChatChangeGroup> {
    let turns = group_turns(entries);
    turns
        .into_iter()
        .enumerate()
        .filter_map(|(idx, turn)| {
            let ids: Vec<String> = turn
                .items
                .into_iter()
                .filter(|item| match &item.body {
                    ChatEntryBody::Assistant { blocks, .. } => blocks
                        .iter()
                        .any(|b| matches!(b, ChatBlock::ToolCall { .. })),
                    ChatEntryBody::ToolResult { .. } => true,
                    ChatEntryBody::Notice {
                        notice: ChatNotice::JobWake { .. },
                    } => true,
                    _ => false,
                })
                .map(|item| item.id.clone())
                .collect();
            (!ids.is_empty()).then(|| axome_protocol::chat::ChatChangeGroup {
                id: format!("turn-{idx}"),
                entries: ids,
            })
        })
        .collect()
}

struct Turn<'a> {
    user: Option<&'a ChatEntry>,
    items: Vec<&'a ChatEntry>,
}

fn group_turns(entries: &[ChatEntry]) -> Vec<Turn<'_>> {
    let mut turns: Vec<Turn<'_>> = Vec::new();
    for entry in entries {
        if matches!(entry.body, ChatEntryBody::User { .. }) {
            turns.push(Turn {
                user: Some(entry),
                items: Vec::new(),
            });
        } else {
            if turns.is_empty() {
                // Skip leading non-visual setup entries so they don't create a
                // phantom empty turn ahead of the first user message.
                let visible = matches!(
                    entry.body,
                    ChatEntryBody::Assistant { .. }
                        | ChatEntryBody::Notice { .. }
                        | ChatEntryBody::Compaction { .. }
                        | ChatEntryBody::BranchSummary { .. }
                        | ChatEntryBody::ContextMoved { .. }
                        | ChatEntryBody::RunEnd { .. }
                );
                if !visible {
                    continue;
                }
                turns.push(Turn {
                    user: None,
                    items: Vec::new(),
                });
            }
            turns.last_mut().unwrap().items.push(entry);
        }
    }
    turns
}

struct TurnSummary {
    duration_ms: u64,
    steps: usize,
    tool_calls: usize,
    thought_blocks: usize,
}

fn summarize_turn(turn: &Turn<'_>) -> TurnSummary {
    let mut duration_ms = 0u64;
    let mut steps = 0usize;
    let mut tool_calls = 0usize;
    let mut thought_blocks = 0usize;
    for entry in &turn.items {
        if let ChatEntryBody::Assistant {
            blocks,
            duration_ms: dur,
            ..
        } = &entry.body
        {
            duration_ms += dur.unwrap_or(0);
            let mut has_call = false;
            for b in blocks {
                match b {
                    ChatBlock::ToolCall { .. } => {
                        tool_calls += 1;
                        has_call = true;
                    }
                    ChatBlock::Thinking { .. } => {
                        thought_blocks += 1;
                    }
                    ChatBlock::Text { .. } => {}
                }
            }
            if has_call {
                steps += 1;
            }
        }
    }
    TurnSummary {
        duration_ms,
        steps,
        tool_calls,
        thought_blocks,
    }
}

fn render_welcome(
    state: &AppState,
    chat: &ChatState,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    out.push(Line::default());
    out.push(Line::from(vec![
        Span::raw("  "),
        palette.accent("Axome CLI"),
    ]));
    out.push(Line::from(vec![
        Span::raw("  "),
        palette.dim(format!("Folder: {}", state.folder)),
    ]));
    let model = chat
        .live
        .selected
        .model
        .as_deref()
        .unwrap_or("(no model selected - press Ctrl+M)");
    out.push(Line::from(vec![
        Span::raw("  "),
        palette.dim(format!(
            "Model: {model} · Effort: {} · Persona: {}",
            thinking_label(chat.live.selected.thinking),
            chat.live.selected.agent.as_deref().unwrap_or("Default")
        )),
    ]));
    out.push(Line::default());

    // Show available root personas if configured.
    let personas: Vec<&str> = chat
        .toolbox
        .agents
        .iter()
        .filter(|a| {
            matches!(
                a.run_as,
                Some(axome_protocol::chat::ChatAgentRunAs::Root)
                    | Some(axome_protocol::chat::ChatAgentRunAs::Any)
            )
        })
        .map(|a| a.name.as_str())
        .collect();
    if !personas.is_empty() {
        let mut spans = vec![Span::raw("  "), palette.dim("Personas:"), Span::raw(" ")];
        let badges: Vec<Span<'static>> = personas
            .iter()
            .map(|p| palette.persona_badge(format!(" {p} ")))
            .collect();
        spans.extend(join_spans(badges, Span::raw(" ")).spans);
        out.push(Line::from(spans));
    }

    let hints = [
        "Ctrl+T session tree · Alt+, settings & roles · Ctrl+M roles/models · Ctrl+P palette",
        "Ctrl+S sessions · Ctrl+D side panel (drag seam or </> to resize) · F6 cycle focus",
        "Type / for modes, skills & harness commands · @ for project files · F1 help",
    ];
    out.push(Line::default());
    for h in hints {
        for line in wrap_text(&format!("  {h}"), w) {
            out.push(Line::from(palette.muted(line)));
        }
    }
    out.push(Line::default());
}

fn render_user_entry(
    entry: &ChatEntry,
    selected: bool,
    has_changes: bool,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let ChatEntryBody::User {
        parts,
        from,
        keywords,
        siblings,
        ..
    } = &entry.body
    else {
        return;
    };

    let mut meta_parts: Vec<Span<'static>> = Vec::new();
    if let Some(sender) = from {
        let label = match sender {
            ChatSender::Agent { name } => {
                format!("From {}", name.as_deref().unwrap_or("parent agent"))
            }
            ChatSender::Extension { id } => format!("ext:{id}"),
        };
        meta_parts.push(palette.dim(label));
    }
    if siblings.len() > 1 {
        let pos = siblings
            .iter()
            .position(|id| id == &entry.id)
            .map(|i| i + 1)
            .unwrap_or(1);
        meta_parts.push(palette.muted(format!("[branch {pos}/{}]", siblings.len())));
    }
    if selected {
        let sib_hint = if siblings.len() > 1 {
            " · [/] siblings"
        } else {
            ""
        };
        let files_hint = if has_changes { " · f files" } else { "" };
        meta_parts.push(palette.muted(format!(
            "Enter/e edit & branch · Space fold{files_hint}{sib_hint} · Esc back"
        )));
    }
    if !meta_parts.is_empty() {
        let marker = if selected {
            palette.accent("▸")
        } else {
            Span::raw(" ")
        };
        let mut spans = vec![marker, Span::raw(" ")];
        spans.extend(join_spans(meta_parts, Span::raw("  ")).spans);
        out.push(Line::from(spans));
    }

    let mut body = String::new();
    for part in parts {
        match part {
            ChatPart::Text { text } => body.push_str(text),
            ChatPart::Paste { text } => {
                let lines = text.lines().count().max(1);
                body.push_str(&format!("[paste: {lines} lines ({} chars)]", text.len()));
            }
            ChatPart::File { path } => {
                body.push_str(&format!("@{path}"));
            }
            ChatPart::Content { name, .. } => {
                body.push_str(&format!("[file:{name}]"));
            }
            ChatPart::Saved { url, image } => {
                let kind = if *image { "img" } else { "file" };
                body.push_str(&format!("[{kind}:{url}]"));
            }
        }
    }

    let body_w = w.saturating_sub(4).max(16);
    out.push(palette.user_cap_top(w));
    let mut rendered_any = false;
    for raw in body.lines() {
        for wrapped in wrap_text(raw, body_w) {
            out.push(palette.user_message_line(Line::from(format!("  {wrapped}")), w));
            rendered_any = true;
        }
    }
    if !rendered_any {
        out.push(palette.user_message_line(Line::from("  "), w));
    }
    out.push(palette.user_cap_bottom(w));
    if !keywords.is_empty() {
        let chips: Vec<Span<'static>> = keywords
            .iter()
            .map(|k| palette.keyword_chip(format!("[{k}]")))
            .collect();
        let mut spans = vec![Span::raw("  "), palette.dim("keywords:"), Span::raw(" ")];
        spans.extend(join_spans(chips, Span::raw(" ")).spans);
        out.push(Line::from(spans));
    }
}

#[allow(clippy::too_many_arguments)]
fn render_assistant_blocks(
    blocks: &[ChatBlock],
    results: &HashMap<&str, &ChatEntry>,
    running_tools: &[ChatToolRun],
    nested_live: &[axome_protocol::chat::ChatNestedProgress],
    tool_origins: &std::collections::BTreeMap<String, String>,
    loaded_nested: &HashMap<String, Vec<axome_protocol::chat::ChatNestedToolCall>>,
    toggled_calls: &HashSet<String>,
    fold_level: FoldLevel,
    work_folded: bool,
    work_indent: usize,
    is_final_assistant: bool,
    palette: &Palette,
    rich: &MarkdownRenderer,
    w: usize,
    out: &mut Vec<Line<'static>>,
    click_targets: &mut Vec<ClickTarget>,
    on_before_final_answer: &mut dyn FnMut(&mut Vec<Line<'static>>, &mut Vec<ClickTarget>),
) {
    let last_call_idx = blocks
        .iter()
        .rposition(|b| matches!(b, ChatBlock::ToolCall { .. }));
    let work_pad = " ".repeat(work_indent);
    let child_pad = " ".repeat(work_indent + 2);

    for (idx, block) in blocks.iter().enumerate() {
        let is_after_last_call = last_call_idx.is_none_or(|c| idx > c);
        match block {
            ChatBlock::Thinking { text, redacted } => {
                if work_folded {
                    continue;
                }
                let show_body = fold_level == FoldLevel::OpenAll;
                let preview = if *redacted {
                    "(redacted thinking)".to_owned()
                } else {
                    first_line_preview(text, w.saturating_sub(work_indent + 14))
                };
                out.push(Line::from(vec![
                    Span::raw(work_pad.clone()),
                    palette.muted("💭"),
                    Span::raw(" "),
                    palette.dim(format!("Thought: {preview}")),
                ]));
                if show_body && !*redacted && !text.trim().is_empty() {
                    for line in text.lines().take(24) {
                        for wrapped in wrap_text(line, w.saturating_sub(work_indent + 4)) {
                            out.push(Line::from(vec![
                                Span::raw(child_pad.clone()),
                                palette.muted(wrapped),
                            ]));
                        }
                    }
                }
            }
            ChatBlock::Text { text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if is_after_last_call && is_final_assistant {
                    on_before_final_answer(out, click_targets);
                    ensure_gap(out);
                    render_markdown_indented(trimmed, rich, w as u16, 2, out);
                } else if !work_folded {
                    // Step narration line before tool calls.
                    let first = first_line_preview(trimmed, w.saturating_sub(work_indent + 4));
                    out.push(Line::from(vec![
                        Span::raw(work_pad.clone()),
                        palette.accent_soft("│"),
                        Span::raw(" "),
                        Span::raw(first),
                    ]));
                    if fold_level != FoldLevel::Folded && trimmed.contains('\n') {
                        render_markdown_indented(trimmed, rich, w as u16, work_indent + 2, out);
                    }
                }
            }
            ChatBlock::ToolCall {
                id,
                name,
                arguments,
                partial,
            } => {
                let result_entry = results.get(id.as_str()).copied();
                let is_blocked = result_entry.is_some_and(|e| {
                    matches!(
                        &e.body,
                        ChatEntryBody::ToolResult {
                            is_error: true,
                            details: Some(d),
                            ..
                        } if d.get("blocked").and_then(|v| v.as_bool()).unwrap_or(false)
                            || d.get("policy").is_some()
                    )
                });
                if work_folded && !is_blocked {
                    continue;
                }
                let start_line = out.len();
                let running = running_tools.iter().find(|t| t.call_id == *id);
                let nested_p = nested_live.iter().find(|n| n.root_call_id == *id);
                let origin = tool_origins.get(name);
                let summary = summarize_tool_call(name, arguments);

                let (glyph, meta, is_err) = if let Some(entry) = result_entry {
                    if let ChatEntryBody::ToolResult {
                        is_error,
                        duration_ms,
                        deliverables,
                        details,
                        ..
                    } = &entry.body
                    {
                        let dur = duration_ms.map(format_duration_ms).unwrap_or_default();
                        let extra = tool_result_extra(name, details.as_ref(), deliverables);
                        let glyph = if is_blocked {
                            palette.warn("⊘")
                        } else if *is_error {
                            palette.err("✗")
                        } else {
                            palette.ok("✓")
                        };
                        let mut parts = Vec::new();
                        if !dur.is_empty() {
                            parts.push(dur);
                        }
                        if !extra.is_empty() {
                            parts.push(extra);
                        }
                        (glyph, parts.join(" · "), *is_error)
                    } else {
                        (palette.ok("✓"), String::new(), false)
                    }
                } else if *partial {
                    (palette.accent("◌"), "streaming args…".to_owned(), false)
                } else {
                    (palette.accent("●"), "running…".to_owned(), false)
                };

                let mut row_spans = vec![
                    Span::raw(work_pad.clone()),
                    glyph,
                    Span::raw(" "),
                    if is_err {
                        palette.err(summary)
                    } else {
                        palette.dim(summary)
                    },
                ];
                if let Some(o) = origin {
                    row_spans.push(Span::raw(" "));
                    row_spans.push(palette.muted(format!("[{o}]")));
                }
                if !meta.is_empty() {
                    row_spans.push(Span::raw("  "));
                    row_spans.push(palette.muted(meta));
                }
                out.push(Line::from(row_spans));

                // Codemode live nested-call strip.
                if let Some(np) = nested_p {
                    let mut spans = vec![
                        Span::raw(child_pad.clone()),
                        palette.muted("codemode:"),
                        Span::raw(" "),
                    ];
                    for c in &np.cells {
                        spans.push(match c {
                            ChatNestedCellState::Running => palette.accent("▪"),
                            ChatNestedCellState::Done => palette.ok("▪"),
                            ChatNestedCellState::Error => palette.err("▪"),
                        });
                    }
                    spans.push(Span::raw("  "));
                    spans.push(palette.dim(format!(
                        "{} calls ({} running, {} failed)",
                        np.total, np.running, np.failed
                    )));
                    out.push(Line::from(spans));
                }

                let expanded =
                    fold_level == FoldLevel::OpenAll || toggled_calls.contains(id) || is_blocked;
                if expanded {
                    if let Some(entry) = result_entry {
                        if let ChatEntryBody::ToolResult {
                            content,
                            details,
                            is_error,
                            ..
                        } = &entry.body
                        {
                            render_tool_output_box(
                                content,
                                details.as_ref(),
                                *is_error,
                                loaded_nested.get(id),
                                work_indent + 2,
                                palette,
                                w,
                                out,
                            );
                        }
                    } else if let Some(run) = running {
                        render_tool_output_box(
                            &run.output,
                            run.details.as_ref(),
                            false,
                            loaded_nested.get(id),
                            work_indent + 2,
                            palette,
                            w,
                            out,
                        );
                    }
                }

                click_targets.push(ClickTarget {
                    line_start: start_line,
                    line_end: out.len(),
                    action: TranscriptAction::ToggleCall(id.clone()),
                });
            }
        }
    }
}

fn render_running_tool_row(
    tool: &ChatToolRun,
    nested_live: &[axome_protocol::chat::ChatNestedProgress],
    tool_origins: &std::collections::BTreeMap<String, String>,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let summary = summarize_tool_call(&tool.name, &tool.arguments);
    let mut row = vec![
        Span::raw("  "),
        palette.accent("●"),
        Span::raw(" "),
        palette.dim(summary),
    ];
    if let Some(o) = tool_origins.get(&tool.name) {
        row.push(Span::raw(format!(" [{o}]")));
    }
    row.push(Span::raw("  "));
    row.push(palette.muted("running…"));
    out.push(Line::from(row));

    if let Some(np) = nested_live.iter().find(|n| n.root_call_id == tool.call_id) {
        let mut spans = vec![Span::raw("    codemode: ")];
        for c in &np.cells {
            spans.push(match c {
                ChatNestedCellState::Running => palette.accent("▪"),
                ChatNestedCellState::Done => palette.ok("▪"),
                ChatNestedCellState::Error => palette.err("▪"),
            });
        }
        spans.push(Span::raw(format!(" ({} calls)", np.total)));
        out.extend(wrap_line(Line::from(spans), w));
    }
}

#[allow(clippy::too_many_arguments)]
fn render_tool_output_box(
    content: &[ChatContent],
    details: Option<&serde_json::Value>,
    is_error: bool,
    nested_calls: Option<&Vec<axome_protocol::chat::ChatNestedToolCall>>,
    indent: usize,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let pad = " ".repeat(indent);
    let mut text = String::new();
    for item in content {
        match item {
            ChatContent::Text { text: t } => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(t);
            }
            ChatContent::Image { mime_type, .. } => {
                text.push_str(&format!("[image: {mime_type}]\n"));
            }
        }
    }

    if let Some(d) = details {
        if let Some(reason) = d.get("reason").and_then(|v| v.as_str()) {
            out.push(Line::from(vec![
                Span::raw(pad.clone()),
                palette.warn(format!("Blocked: {reason}")),
            ]));
        }
        if let Some(files) = d.get("files").and_then(|v| v.as_array()) {
            if !files.is_empty() {
                let paths: Vec<&str> = files
                    .iter()
                    .filter_map(|f| f.get("path").and_then(|p| p.as_str()))
                    .take(8)
                    .collect();
                if !paths.is_empty() {
                    out.push(Line::from(vec![
                        Span::raw(pad.clone()),
                        palette.dim(format!("Files: {}", paths.join(", "))),
                    ]));
                }
            }
        }
    }

    let max_lines = 18;
    let all_lines: Vec<&str> = text.lines().collect();
    for line in all_lines.iter().take(max_lines) {
        let styled_span = if line.starts_with('+') && !line.starts_with("+++") {
            palette.ok(*line)
        } else if (line.starts_with('-') && !line.starts_with("---")) || is_error {
            palette.err(*line)
        } else {
            palette.muted(*line)
        };
        for wrapped in wrap_line(Line::from(styled_span), w.saturating_sub(indent + 2)) {
            let mut spans = vec![Span::raw(pad.clone()), palette.border("│"), Span::raw(" ")];
            spans.extend(wrapped.spans);
            out.push(Line::from(spans));
        }
    }
    if all_lines.len() > max_lines {
        out.push(Line::from(vec![
            Span::raw(pad.clone()),
            palette.border("│"),
            Span::raw(" "),
            palette.dim(format!("… {} more lines", all_lines.len() - max_lines)),
        ]));
    }

    if let Some(nested) = nested_calls {
        for call in nested.iter().take(12) {
            let g = if call.is_error {
                palette.err("✗")
            } else {
                palette.ok("✓")
            };
            out.push(Line::from(vec![
                Span::raw(pad.clone()),
                palette.border("│"),
                Span::raw(" "),
                g,
                Span::raw(" "),
                palette.dim(summarize_tool_call(&call.name, &call.arguments)),
            ]));
        }
    }
}

fn render_notice(
    notice: &ChatNotice,
    palette: &Palette,
    w: usize,
    indent: usize,
    out: &mut Vec<Line<'static>>,
) {
    let line = match notice {
        ChatNotice::JobWake { deliverables, .. } => {
            let items: Vec<String> = deliverables
                .iter()
                .map(|d| match d {
                    ChatDeliverable::Command {
                        command,
                        exit,
                        is_error,
                        ..
                    } => {
                        let status = format_exit(exit.as_ref());
                        let tag = if *is_error { "failed" } else { "done" };
                        format!("cmd `{}` ({tag}{status})", first_line_preview(command, 40))
                    }
                    ChatDeliverable::Script {
                        label,
                        calls,
                        failed_calls,
                        ..
                    } => format!("script `{label}` ({calls} calls, {failed_calls} failed)"),
                    ChatDeliverable::Child {
                        agent,
                        team,
                        is_error,
                        ..
                    } => {
                        let who = team
                            .as_ref()
                            .map(|t| format!("{}/{}", t.name.as_deref().unwrap_or(&t.id), t.member))
                            .or_else(|| agent.clone())
                            .unwrap_or_else(|| "subagent".to_owned());
                        let tag = if *is_error { "failed" } else { "finished" };
                        format!("{who} {tag}")
                    }
                })
                .collect();
            format!("Job update: {}", items.join(" · "))
        }
        ChatNotice::Mail { sender, text } => format!("Mail from {sender}: {text}"),
        ChatNotice::TurnBudget { text } => format!("Turn budget: {text}"),
        ChatNotice::YieldNudge { text } => format!("Yield: {text}"),
        ChatNotice::Host { text } => text.clone(),
        ChatNotice::Extension { id, text } => format!("[ext:{id}] {text}"),
    };
    let pad = " ".repeat(indent);
    for wrapped in wrap_text(&line, w.saturating_sub(indent + 2)) {
        out.push(Line::from(vec![
            Span::raw(pad.clone()),
            palette.dim(wrapped),
        ]));
    }
}

fn render_run_end(
    outcome: ChatRunOutcome,
    reason: Option<&str>,
    chat: &ChatState,
    palette: &Palette,
    out: &mut Vec<Line<'static>>,
) {
    match outcome {
        ChatRunOutcome::Done => {}
        ChatRunOutcome::Aborted => {
            ensure_gap(out);
            let active_jobs = chat
                .live
                .jobs
                .iter()
                .filter(|j| j.status.is_active())
                .count();
            let extra = if active_jobs > 0 {
                format!(" ({active_jobs} background job(s) still running)")
            } else {
                String::new()
            };
            out.push(Line::from(vec![
                Span::raw("  "),
                palette.warn(format!("Stopped.{extra}")),
            ]));
        }
        ChatRunOutcome::Failed => {
            ensure_gap(out);
            let msg = reason.unwrap_or("turn failed");
            out.push(Line::from(vec![
                Span::raw("  "),
                palette.err(format!("Turn failed: {msg}")),
            ]));
        }
        ChatRunOutcome::Interrupted => {
            ensure_gap(out);
            out.push(Line::from(vec![
                Span::raw("  "),
                palette.warn("Interrupted."),
            ]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_entry(id: &str, text: &str, anchor: Option<&str>) -> ChatEntry {
        ChatEntry {
            id: id.to_owned(),
            timestamp: String::new(),
            body: ChatEntryBody::User {
                parts: vec![ChatPart::Text {
                    text: text.to_owned(),
                }],
                anchor: anchor.map(str::to_owned),
                siblings: vec![id.to_owned()],
                from: None,
                keywords: Vec::new(),
            },
        }
    }

    #[test]
    fn group_turns_skips_leading_setup_changes_and_preserves_consecutive_user_entries() {
        let entries = vec![
            ChatEntry {
                id: "e0".into(),
                timestamp: String::new(),
                body: ChatEntryBody::AgentChange {
                    agent: Some("axophyte".into()),
                },
            },
            ChatEntry {
                id: "e1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::ModelChange {
                    model: "anthropic/claude".into(),
                },
            },
            user_entry("u1", "first", None),
            user_entry("u2", "second", Some("u1")),
        ];
        let turns = group_turns(&entries);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].user.map(|e| e.id.as_str()), Some("u1"));
        assert_eq!(turns[1].user.map(|e| e.id.as_str()), Some("u2"));
    }

    #[test]
    fn changes_card_collapses_to_one_line_and_expands_with_display_paths() {
        use crate::theme::ThemeMode;
        use axome_protocol::{
            chat::{ChatBlob, ChatFileChange},
            file_diff::GitStatus,
        };

        let palette = Palette::with_mode(ThemeMode::Axome);
        let files = vec![
            ChatFileChange {
                path: "/repo/Nix/dot.nix/flake.lock".into(),
                key: "L3JlcG8vTml4L2RvdC5uaXgvZmxha2UubG9jaw".into(),
                url: None,
                status: GitStatus::Modified,
                before: Some(ChatBlob {
                    session_id: "s1".into(),
                    sha: "old".into(),
                }),
                after: Some(ChatBlob {
                    session_id: "s1".into(),
                    sha: "new".into(),
                }),
                binary: false,
                omitted: false,
                discontinuous: false,
                additions: Some(4),
                deletions: Some(4),
                observed: true,
                unfinished: false,
            },
            ChatFileChange {
                path: "/repo/Nix/dot.nix/modules/settings.nix".into(),
                key: "L3JlcG8vTml4L2RvdC5uaXgvbW9kdWxlcy9zZXR0aW5ncy5uaXg".into(),
                url: None,
                status: GitStatus::Modified,
                before: Some(ChatBlob {
                    session_id: "s1".into(),
                    sha: "old2".into(),
                }),
                after: Some(ChatBlob {
                    session_id: "s1".into(),
                    sha: "new2".into(),
                }),
                binary: false,
                omitted: false,
                discontinuous: false,
                additions: Some(5),
                deletions: Some(3),
                observed: false,
                unfinished: false,
            },
        ];

        // Collapsed (default): 1 compact line, toggle target only, no raw base64 key.
        let mut collapsed = Vec::new();
        let mut collapsed_targets = Vec::new();
        render_changes_card(
            "turn-0",
            &files,
            "/repo/Nix/dot.nix",
            Some("s1"),
            false,
            &palette,
            100,
            &mut collapsed,
            &mut collapsed_targets,
        );
        assert_eq!(collapsed.len(), 1);
        let collapsed_text: String = collapsed[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(collapsed_text.contains("▸ 2 files changed"));
        assert!(collapsed_text.contains("+9"));
        assert!(collapsed_text.contains("-7"));
        assert!(!collapsed_text.contains("L3JlcG8v"));
        assert_eq!(collapsed_targets.len(), 1);
        assert!(matches!(
            &collapsed_targets[0].action,
            TranscriptAction::ToggleChanges(id) if id == "turn-0"
        ));

        // Expanded: header + 2 relative file rows, each clickable to its diff.
        let mut expanded = Vec::new();
        let mut expanded_targets = Vec::new();
        render_changes_card(
            "turn-0",
            &files,
            "/repo/Nix/dot.nix",
            Some("s1"),
            true,
            &palette,
            100,
            &mut expanded,
            &mut expanded_targets,
        );
        assert_eq!(expanded.len(), 3);
        let row1: String = expanded[1]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        let row2: String = expanded[2]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(row1.contains("flake.lock") && row1.contains("cmd"));
        assert!(row2.contains("modules/settings.nix"));
        assert!(!row1.contains("L3JlcG8v") && !row2.contains("L3JlcG8v"));
        assert_eq!(expanded_targets.len(), 3);
        assert!(matches!(
            &expanded_targets[1].action,
            TranscriptAction::OpenChangeDiff { group_id, key }
                if group_id == "turn-0" && key == &files[0].key
        ));
    }

    #[test]
    fn transcript_vertical_spacing_is_uniform_and_folds_job_wakes() {
        use crate::theme::ThemeMode;
        use axome_protocol::{
            chat::{
                ChatBlob, ChatChanges, ChatFileChange, ChatServiceTier, ChatThinking, ChatUsage,
            },
            file_diff::GitStatus,
        };
        use std::collections::BTreeMap;

        let empty_usage = || ChatUsage {
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            total_tokens: 0,
            cost: None,
            cost_billed: false,
        };

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = palette.markdown_renderer();
        let mut state = AppState::new("/repo/Nix/dot.nix".into());
        let mut chat = crate::state::test_chat();
        chat.entries = vec![
            user_entry("u1", "configure axome-cli", None),
            ChatEntry {
                id: "a1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks: vec![ChatBlock::ToolCall {
                        id: "c1".into(),
                        name: "bash".into(),
                        arguments: serde_json::json!({ "command": "git diff" }),
                        partial: false,
                    }],
                    model: "openai-codex/gpt-6.2-sol".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: Some(ChatThinking::Medium),
                    duration_ms: Some(34_000),
                    stop_reason: ChatStopReason::ToolUse,
                    error: None,
                    setup: None,
                    usage: empty_usage(),
                    provider_unavailable: false,
                },
            },
            ChatEntry {
                id: "n1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Notice {
                    notice: ChatNotice::JobWake {
                        jobs: Vec::new(),
                        deliverables: vec![ChatDeliverable::Command {
                            job_id: "j1".into(),
                            command: "git diff --check".into(),
                            exit: None,
                            is_error: true,
                        }],
                    },
                },
            },
            ChatEntry {
                id: "a2".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks: vec![ChatBlock::Text {
                        text: "First paragraph.\n\nSecond paragraph.".into(),
                    }],
                    model: "openai-codex/gpt-6.2-sol".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: Some(ChatThinking::Medium),
                    duration_ms: Some(1_000),
                    stop_reason: ChatStopReason::Stop,
                    error: None,
                    setup: None,
                    usage: empty_usage(),
                    provider_unavailable: false,
                },
            },
            user_entry("u2", "follow-up question", None),
        ];
        state.chat = Some(chat);

        let mut groups = BTreeMap::new();
        groups.insert(
            "turn-0".into(),
            vec![ChatFileChange {
                path: "/repo/Nix/dot.nix/flake.lock".into(),
                key: "k1".into(),
                url: None,
                status: GitStatus::Modified,
                before: Some(ChatBlob {
                    session_id: "s1".into(),
                    sha: "old".into(),
                }),
                after: Some(ChatBlob {
                    session_id: "s1".into(),
                    sha: "new".into(),
                }),
                binary: false,
                omitted: false,
                discontinuous: false,
                additions: Some(9),
                deletions: Some(7),
                observed: false,
                unfinished: false,
            }],
        );
        state.changes = Some(ChatChanges {
            session: Vec::new(),
            groups,
        });

        let rendered = render_transcript(&state, &palette, &rich, 100);
        let texts: Vec<String> = rendered
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();

        // Never produce consecutive blank lines.
        assert!(
            !texts.windows(2).any(|w| w[0].is_empty() && w[1].is_empty()),
            "unexpected double blank line in {texts:#?}"
        );
        // Folded JobWake must not leak above the answer.
        assert!(
            !texts.iter().any(|t| t.contains("Job update:")),
            "folded JobWake leaked into transcript: {texts:#?}"
        );

        let worked_i = texts
            .iter()
            .position(|t| t.contains("▸ Worked for"))
            .unwrap();
        let para1_i = texts
            .iter()
            .position(|t| t.contains("First paragraph."))
            .unwrap();
        let para2_i = texts
            .iter()
            .position(|t| t.contains("Second paragraph."))
            .unwrap();
        let footer_i = texts
            .iter()
            .position(|t| t.contains("openai-codex/gpt-6.2-sol"))
            .unwrap();
        let changes_i = texts
            .iter()
            .position(|t| t.contains("▸ 1 file changed"))
            .unwrap();

        let groups_req = build_turn_change_groups(&state.chat.as_ref().unwrap().entries);
        assert_eq!(groups_req.len(), 1);
        assert_eq!(groups_req[0].id, "turn-0");
        assert_eq!(groups_req[0].entries, vec!["a1", "n1"]);

        assert!(texts[worked_i - 1].is_empty(), "need 1 gap before Worked");
        assert_eq!(changes_i, worked_i + 1, "changes sits right under Worked");
        assert!(texts[changes_i + 1].is_empty(), "need 1 gap before answer");
        assert_eq!(para1_i, changes_i + 2);
        assert_eq!(para2_i, para1_i + 2);
        assert!(texts[footer_i - 1].is_empty(), "need 1 gap before footer");
        assert!(
            texts[footer_i + 1].is_empty(),
            "need 1 gap before next user turn"
        );
    }
}
