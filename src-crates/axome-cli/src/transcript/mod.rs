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
        out.push(Line::default());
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
        let anchor = out.len();

        // User message (if this turn started with one).
        if let Some(user_entry) = turn.user {
            let is_selected = state.selected_turn.as_deref() == Some(user_entry.id.as_str());
            turn_anchors.push(TurnAnchor {
                turn_idx,
                line: anchor,
                user_entry_id: user_entry.id.clone(),
            });
            render_user_entry(user_entry, is_selected, palette, w, &mut out);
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

        // Summary header for finished work when there were tool calls or thoughts.
        if summary.tool_calls > 0 || summary.thought_blocks > 0 {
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
                        is_final_assistant,
                        palette,
                        rich,
                        w,
                        &mut out,
                        &mut click_targets,
                    );

                    if let Some(err) = error {
                        out.push(Line::from(vec![
                            Span::raw("  "),
                            palette.err(format!("Turn failed: {err}")),
                        ]));
                    } else if matches!(stop_reason, ChatStopReason::Length) {
                        out.push(Line::from(vec![
                            Span::raw("  "),
                            palette.warn("Reached output token limit."),
                        ]));
                    }

                    if is_final_assistant {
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
                    render_notice(notice, palette, w, &mut out);
                }
                ChatEntryBody::Compaction {
                    tokens_before,
                    summary,
                } => {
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
                    out.push(palette.labeled_rule("Branch summary", w));
                    if state.fold_level == FoldLevel::OpenAll && !summary.is_empty() {
                        render_markdown_indented(summary, rich, width, 4, &mut out);
                    }
                }
                ChatEntryBody::ContextMoved { blocks } => {
                    out.push(
                        palette.labeled_rule(&format!("Moved {blocks} block(s) to artifact://"), w),
                    );
                }
                ChatEntryBody::RunEnd { outcome, reason } => {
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

        // Per-turn changed files card when changes are available for this turn's group.
        if let Some(changes) = state.changes.as_ref() {
            let group_id = format!("turn-{turn_idx}");
            if let Some(files) = changes.groups.get(&group_id) {
                if !files.is_empty() {
                    let line_idx = out.len();
                    render_changes_card(files, palette, w, &mut out);
                    click_targets.push(ClickTarget {
                        line_start: line_idx,
                        line_end: out.len(),
                        action: TranscriptAction::OpenChangesDrawer,
                    });
                }
            }
        }

        out.push(Line::default());
    }

    // Live streaming assistant blocks (in progress).
    if let Some(streaming) = chat.streaming.as_ref() {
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
            true,
            palette,
            rich,
            w,
            &mut out,
            &mut click_targets,
        );
    }

    // Active background/running tools without finalized results yet.
    if !chat.live.tools.is_empty() && chat.streaming.is_none() {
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
            let start = out.len();
            render_changes_card(&changes.session, palette, w, &mut out);
            click_targets.push(ClickTarget {
                line_start: start,
                line_end: out.len(),
                action: TranscriptAction::OpenChangesDrawer,
            });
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

/// Builds the `ChatChangeGroup` list matching `group_turns` so `chat_changes`
/// returns accurate per-turn net file diffs.
pub fn build_turn_change_groups(
    entries: &[ChatEntry],
) -> Vec<axome_protocol::chat::ChatChangeGroup> {
    let turns = group_turns(entries);
    turns
        .into_iter()
        .enumerate()
        .map(|(idx, turn)| {
            let mut ids = Vec::new();
            if let Some(u) = turn.user {
                ids.push(u.id.clone());
            }
            for item in turn.items {
                ids.push(item.id.clone());
            }
            axome_protocol::chat::ChatChangeGroup {
                id: format!("turn-{idx}"),
                entries: ids,
            }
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
        "Ctrl+T session tree · Ctrl+, settings & roles · Ctrl+M roles/models · Ctrl+P palette",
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
        meta_parts.push(palette.muted(format!(
            "Enter/e edit & branch · Space fold{sib_hint} · Esc back"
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
    out.push(Line::default());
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
    is_final_assistant: bool,
    palette: &Palette,
    rich: &MarkdownRenderer,
    w: usize,
    out: &mut Vec<Line<'static>>,
    click_targets: &mut Vec<ClickTarget>,
) {
    let last_call_idx = blocks
        .iter()
        .rposition(|b| matches!(b, ChatBlock::ToolCall { .. }));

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
                    first_line_preview(text, w.saturating_sub(16))
                };
                out.push(Line::from(vec![
                    Span::raw("  "),
                    palette.muted("💭"),
                    Span::raw(" "),
                    palette.dim(format!("Thought: {preview}")),
                ]));
                if show_body && !*redacted && !text.trim().is_empty() {
                    for line in text.lines().take(24) {
                        for wrapped in wrap_text(line, w.saturating_sub(6)) {
                            out.push(Line::from(vec![Span::raw("    "), palette.muted(wrapped)]));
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
                    render_markdown_indented(trimmed, rich, w as u16, 2, out);
                    out.push(Line::default());
                } else if !work_folded {
                    // Step narration line before tool calls.
                    let first = first_line_preview(trimmed, w.saturating_sub(6));
                    out.push(Line::from(vec![
                        Span::raw("  "),
                        palette.accent_soft("│"),
                        Span::raw(" "),
                        Span::raw(first),
                    ]));
                    if fold_level != FoldLevel::Folded && trimmed.contains('\n') {
                        render_markdown_indented(trimmed, rich, w as u16, 4, out);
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
                    Span::raw("  "),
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
                        Span::raw("    "),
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

fn render_tool_output_box(
    content: &[ChatContent],
    details: Option<&serde_json::Value>,
    is_error: bool,
    nested_calls: Option<&Vec<axome_protocol::chat::ChatNestedToolCall>>,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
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
                Span::raw("    "),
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
                        Span::raw("    "),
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
        for wrapped in wrap_line(Line::from(styled_span), w.saturating_sub(6)) {
            let mut spans = vec![Span::raw("    "), palette.border("│"), Span::raw(" ")];
            spans.extend(wrapped.spans);
            out.push(Line::from(spans));
        }
    }
    if all_lines.len() > max_lines {
        out.push(Line::from(vec![
            Span::raw("    "),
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
                Span::raw("    "),
                palette.border("│"),
                Span::raw(" "),
                g,
                Span::raw(" "),
                palette.dim(summarize_tool_call(&call.name, &call.arguments)),
            ]));
        }
    }
}

fn render_notice(notice: &ChatNotice, palette: &Palette, w: usize, out: &mut Vec<Line<'static>>) {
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
    for wrapped in wrap_text(&line, w.saturating_sub(4)) {
        out.push(Line::from(vec![Span::raw("  "), palette.dim(wrapped)]));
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
            let msg = reason.unwrap_or("turn failed");
            out.push(Line::from(vec![
                Span::raw("  "),
                palette.err(format!("Turn failed: {msg}")),
            ]));
        }
        ChatRunOutcome::Interrupted => {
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
}
