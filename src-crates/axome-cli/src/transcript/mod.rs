//! Transcript projection: transforms [`ChatState`] into step-grouped,
//! syntax-highlighted Ratatui [`Line`]s using [`MarkdownRenderer`].

mod cards;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use axome_protocol::chat::{
    ChatBlock, ChatCompactionReason, ChatContent, ChatDeliverable, ChatEntry, ChatEntryBody,
    ChatFileChange, ChatMaintenance, ChatNestedCellState, ChatNotice, ChatPart, ChatRunOutcome,
    ChatSender, ChatState, ChatStopReason, ChatToolRun,
};
use ratatui::text::{Line, Span};

use crate::images::{
    hash_key, inline_max_rows, is_image_path, ImageRender, ImageSource, ImageStore, INLINE_MAX_COLS,
};
use crate::markdown::MarkdownRenderer;
use crate::state::{
    backend_label, thinking_label, AppState, ClickTarget, FoldLevel, TranscriptAction, TurnAnchor,
};
use crate::theme::{join_spans, truncate_str, wrap_line, wrap_text, Palette};

pub use self::cards::{first_line_preview, format_duration_ms, format_tokens, summarize_tool_call};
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
    viewport_height: usize,
    images: &mut ImageStore,
) -> RenderedTranscript {
    let Some(chat) = state.chat.as_ref() else {
        return RenderedTranscript {
            lines: vec![
                Line::default(),
                Line::from(vec![
                    Span::raw("  "),
                    palette.accent("Loading Axome session…"),
                ]),
            ],
            turn_anchors: Vec::new(),
            click_targets: Vec::new(),
        };
    };

    // Index tool results by call_id so each tool call row pairs cleanly with its output.
    let mut results = HashMap::new();
    for entry in &chat.entries {
        if let ChatEntryBody::ToolResult { call_id, .. } = &entry.body {
            results.insert(call_id.as_str(), entry);
        }
    }

    let mut writer = Writer {
        state,
        chat,
        palette,
        rich,
        results,
        w: usize::from(width.max(20)),
        max_img_rows: inline_max_rows(viewport_height),
        images,
        out: Vec::new(),
        turn_anchors: Vec::new(),
        click_targets: Vec::new(),
    };
    writer.render();
    RenderedTranscript {
        lines: writer.out,
        turn_anchors: writer.turn_anchors,
        click_targets: writer.click_targets,
    }
}

/// Frame-local transcript writer: the rows, turn anchors and click targets
/// being built, plus the borrowed inputs every section renders from.
struct Writer<'a> {
    state: &'a AppState,
    chat: &'a ChatState,
    palette: &'a Palette,
    rich: &'a MarkdownRenderer,
    results: HashMap<&'a str, &'a ChatEntry>,
    w: usize,
    max_img_rows: u16,
    images: &'a mut ImageStore,
    out: Vec<Line<'static>>,
    turn_anchors: Vec<TurnAnchor>,
    click_targets: Vec<ClickTarget>,
}

/// A finished turn's changes card, taken once by the first boundary reached.
struct PendingCard<'a> {
    group_id: String,
    files: &'a [ChatFileChange],
    /// Opens its own section when no work header sits above it.
    gap: bool,
}

/// Persona, mode, model and effort of the previous answer footer.
type FooterKey = (Option<String>, Option<String>, String, String);

impl Writer<'_> {
    fn render(&mut self) {
        let (state, chat, palette, w) = (self.state, self.chat, self.palette, self.w);

        // Extension diagnostics banner above transcript (matches desktop Axome).
        if !chat.extension_diagnostics.is_empty() {
            self.out.push(Line::from(palette.warn(format!(
                "  ! {} extension diagnostic(s) - press Ctrl+E or open Exts drawer",
                chat.extension_diagnostics.len()
            ))));
            for diag in chat.extension_diagnostics.iter().take(3) {
                for line in wrap_text(&format!("    {diag}"), w.saturating_sub(2)) {
                    self.out.push(Line::from(palette.dim(line)));
                }
            }
        }

        if state.is_new_session() {
            render_welcome(
                state,
                chat,
                palette,
                w,
                &mut self.out,
                &mut self.click_targets,
            );
        }

        // Group entries into logical turns (each User entry starts a new turn).
        let turns = group_turns(&chat.entries);
        let mut prev_footer_key = None;
        let mut rendered_streaming_in_turn = false;
        for (turn_idx, turn) in turns.iter().enumerate() {
            let is_latest = turn_idx + 1 == turns.len();
            let anchor_idx = turn.user.map(|user| self.user_entry(turn_idx, user));
            if is_latest && (chat.live.running || chat.streaming.is_some()) {
                rendered_streaming_in_turn = true;
                self.live_turn(turn_idx, turn);
            } else {
                self.finished_turn(turn_idx, turn, is_latest, &mut prev_footer_key);
            }
            if let Some(idx) = anchor_idx {
                self.turn_anchors[idx].line_end = self.out.len();
            }
        }

        // Live streaming assistant blocks when there were no user turns yet.
        if !rendered_streaming_in_turn {
            if let Some(streaming) = chat.streaming.as_ref() {
                ensure_gap(&mut self.out);
                self.assistant_blocks(streaming, false, 2, true, &mut None);
            } else if !chat.live.tools.is_empty() {
                ensure_gap(&mut self.out);
                for tool in &chat.live.tools {
                    render_running_tool_row(
                        tool,
                        &chat.live.nested_calls,
                        &chat.tool_origins,
                        2,
                        palette,
                        w,
                        &mut self.out,
                    );
                }
            }
        }

        // Maintenance rule outside a turn (Compacting / Shaking / Summarizing branch).
        if let Some(maint) = chat.live.maintenance {
            ensure_gap(&mut self.out);
            let label = match maint {
                ChatMaintenance::Compact => "Compacting…",
                ChatMaintenance::Shake => "Shaking context…",
                ChatMaintenance::BranchSummary => "Summarizing branch…",
                ChatMaintenance::BackendSwitch => "Switching backend…",
            };
            self.out.push(palette.labeled_rule(label, w));
        }

        // Pending `ask` card directly in transcript.
        if let (Some(questions), Some(draft)) =
            (chat.live.questions.first(), state.ask_draft.as_ref())
        {
            ensure_gap(&mut self.out);
            let start = self.out.len();
            render_ask_card(
                questions,
                draft,
                state.focus == crate::state::Focus::AskCard,
                palette,
                self.rich,
                w,
                &mut self.out,
            );
            self.click_targets.push(ClickTarget {
                line_start: start,
                line_end: self.out.len(),
                action: TranscriptAction::FocusAsk,
            });
        }

        // Pending reviewed result / plan review card directly in transcript.
        if let (Some(review), Some(draft)) =
            (chat.live.reviews.first(), state.review_draft.as_ref())
        {
            ensure_gap(&mut self.out);
            let start = self.out.len();
            render_review_card(
                review,
                draft,
                state.focus == crate::state::Focus::ReviewCard,
                palette,
                w,
                &mut self.out,
            );
            self.click_targets.push(ClickTarget {
                line_start: start,
                line_end: self.out.len(),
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
                ensure_gap(&mut self.out);
                self.changes_card("session", &changes.session);
            }
        }

        // Inline `!cmd` / `!!cmd` local shell runs (never sent to the model unless attached).
        for (idx, run) in state.shell_runs.iter().enumerate() {
            ensure_gap(&mut self.out);
            render_local_shell_run(idx, run, palette, w, &mut self.out, &mut self.click_targets);
        }

        while self.out.last().is_some_and(|l| l.spans.is_empty()) {
            self.out.pop();
        }
    }

    /// Renders a turn's user message and returns its anchor index.
    fn user_entry(&mut self, turn_idx: usize, user_entry: &ChatEntry) -> usize {
        let state = self.state;
        ensure_gap(&mut self.out);
        let anchor = self.out.len();
        let anchor_idx = self.turn_anchors.len();
        self.turn_anchors.push(TurnAnchor {
            turn_idx,
            line_start: anchor,
            line_end: anchor,
            user_entry_id: user_entry.id.clone(),
        });
        let has_changes = state.changes.as_ref().is_some_and(|c| {
            c.groups
                .get(&turn_group_id(turn_idx))
                .is_some_and(|f| !f.is_empty())
        });
        render_user_entry(
            user_entry,
            state.selected_turn.as_deref() == Some(user_entry.id.as_str()),
            has_changes,
            state.session_id(),
            Path::new(&state.folder),
            self.palette,
            self.w,
            self.max_img_rows,
            self.images,
            &mut self.out,
        );
        anchor_idx
    }

    /// Renders a finished turn: the work summary header, assistant entries,
    /// notices and maintenance rules, with its changes card at the first of
    /// the answer, final, error/length, maintenance or turn-end boundaries.
    fn finished_turn(
        &mut self,
        turn_idx: usize,
        turn: &Turn<'_>,
        is_latest: bool,
        prev_footer_key: &mut Option<FooterKey>,
    ) {
        let (state, chat, palette, w) = (self.state, self.chat, self.palette, self.w);
        // Collect work steps & final assistant text across all assistant entries in this turn.
        let summary = summarize_turn(turn);
        let default_folded = match state.fold_level {
            FoldLevel::Folded => true,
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
            ensure_gap(&mut self.out);
            let line_idx = self.out.len();
            let caret = if work_folded { "▸" } else { "▾" };
            let dur = format_duration_ms(summary.duration_ms);
            let label = format!(
                "{caret} Worked for {dur} · {} step{} · {} tool call{}",
                summary.steps.max(1),
                if summary.steps.max(1) == 1 { "" } else { "s" },
                summary.tool_calls,
                if summary.tool_calls == 1 { "" } else { "s" },
            );
            self.out
                .push(Line::from(vec![Span::raw("  "), palette.dim(label)]));
            self.click_targets.push(ClickTarget {
                line_start: line_idx,
                line_end: line_idx + 1,
                action: TranscriptAction::ToggleTurn(turn_idx),
            });
            if work_folded && self.images.active() {
                render_folded_turn_tool_images(
                    turn,
                    palette,
                    w,
                    self.max_img_rows,
                    self.images,
                    &mut self.out,
                );
            }
        }

        // Render assistant entries, notices, and maintenance rules inside the turn.
        let last_assistant_idx = turn
            .items
            .iter()
            .rposition(|e| matches!(e.body, ChatEntryBody::Assistant { .. }));
        let group_id = turn_group_id(turn_idx);
        let mut card = state
            .changes
            .as_ref()
            .and_then(|c| c.groups.get(&group_id))
            .filter(|f| !f.is_empty())
            .map(|files| PendingCard {
                group_id,
                files,
                gap: !has_work_header,
            });

        let mut item_idx = 0;
        while item_idx < turn.items.len() {
            let current_idx = item_idx;
            item_idx += 1;
            let entry = &turn.items[current_idx];
            if let (
                ChatEntryBody::Compaction {
                    reason: Some(ChatCompactionReason::BackendSwitch),
                    summary,
                    ..
                },
                Some(ChatEntry {
                    body:
                        ChatEntryBody::BackendChange {
                            to, seeded: true, ..
                        },
                    ..
                }),
            ) = (&entry.body, turn.items.get(current_idx + 1))
            {
                self.flush_card(&mut card);
                ensure_gap(&mut self.out);
                let label = format!("Switched to {} · seeded from history", backend_label(to));
                self.out.push(palette.labeled_rule(&label, w));
                if state.fold_level == FoldLevel::OpenAll && !summary.is_empty() {
                    self.rich.append(summary, w, 4, &mut self.out);
                }
                item_idx += 1;
                continue;
            }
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
                    let is_final_assistant = Some(current_idx) == last_assistant_idx
                        && (!is_latest || chat.streaming.is_none());
                    self.assistant_blocks(
                        blocks,
                        work_folded,
                        work_indent,
                        is_final_assistant,
                        &mut card,
                    );

                    if is_final_assistant {
                        self.flush_card(&mut card);
                    }

                    if let Some(err) = error {
                        self.flush_card(&mut card);
                        ensure_gap(&mut self.out);
                        self.out.push(Line::from(vec![
                            Span::raw("  "),
                            palette.err(format!("Turn failed: {err}")),
                        ]));
                    } else if matches!(stop_reason, ChatStopReason::Length) {
                        self.flush_card(&mut card);
                        ensure_gap(&mut self.out);
                        self.out.push(Line::from(vec![
                            Span::raw("  "),
                            palette.warn("Reached output token limit."),
                        ]));
                    }

                    if is_final_assistant {
                        ensure_gap(&mut self.out);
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
                        *prev_footer_key = Some((persona, mode, model.clone(), effort));
                        let mut spans = vec![Span::raw("  ")];
                        spans.extend(footer.spans);
                        self.out.push(Line::from(spans));
                    }
                }
                ChatEntryBody::Notice { notice } => {
                    let is_job_wake = matches!(notice, ChatNotice::JobWake { .. });
                    if is_job_wake && has_work_header && work_folded {
                        continue;
                    }
                    if !is_job_wake {
                        ensure_gap(&mut self.out);
                    }
                    let indent = if is_job_wake { work_indent } else { 2 };
                    render_notice(notice, palette, w, indent, &mut self.out);
                }
                ChatEntryBody::BackendChange { to, seeded, .. } => {
                    self.flush_card(&mut card);
                    ensure_gap(&mut self.out);
                    let target = backend_label(to);
                    let label = if *seeded {
                        format!("Switched to {target} · seeded from history")
                    } else {
                        format!("Switched to {target}")
                    };
                    self.out.push(palette.labeled_rule(&label, w));
                }
                ChatEntryBody::Compaction {
                    tokens_before,
                    summary,
                    reason,
                } => {
                    self.flush_card(&mut card);
                    ensure_gap(&mut self.out);
                    let label = match reason {
                        Some(ChatCompactionReason::Fork) => {
                            "Forked into a fresh session".to_string()
                        }
                        Some(ChatCompactionReason::BackendSwitch) => {
                            "Switched provider".to_string()
                        }
                        _ => format!(
                            "Compacted · {} tokens before",
                            format_tokens(*tokens_before)
                        ),
                    };
                    self.out.push(palette.labeled_rule(&label, w));
                    if state.fold_level == FoldLevel::OpenAll && !summary.is_empty() {
                        self.rich.append(summary, w, 4, &mut self.out);
                    }
                }
                ChatEntryBody::BranchSummary { summary } => {
                    self.flush_card(&mut card);
                    ensure_gap(&mut self.out);
                    self.out.push(palette.labeled_rule("Branch summary", w));
                    if state.fold_level == FoldLevel::OpenAll && !summary.is_empty() {
                        self.rich.append(summary, w, 4, &mut self.out);
                    }
                }
                ChatEntryBody::ContextMoved { blocks } => {
                    self.flush_card(&mut card);
                    ensure_gap(&mut self.out);
                    self.out.push(
                        palette.labeled_rule(&format!("Moved {blocks} block(s) to artifact://"), w),
                    );
                }
                ChatEntryBody::RunEnd { outcome, reason } => {
                    self.flush_card(&mut card);
                    render_run_end(*outcome, reason.as_deref(), chat, palette, &mut self.out);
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

        self.flush_card(&mut card);
    }

    /// Renders the pending changes card, if any, the first time a boundary asks.
    fn flush_card(&mut self, card: &mut Option<PendingCard<'_>>) {
        let Some(card) = card.take() else {
            return;
        };
        if card.gap {
            ensure_gap(&mut self.out);
        }
        self.changes_card(&card.group_id, card.files);
    }

    fn changes_card(&mut self, group_id: &str, files: &[ChatFileChange]) {
        let state = self.state;
        let default_open = state.fold_level == FoldLevel::OpenAll;
        let expanded = if state.toggled_changes.contains(group_id) {
            !default_open
        } else {
            default_open
        };
        render_changes_card(
            group_id,
            files,
            &state.folder,
            state.session_id(),
            expanded,
            self.palette,
            self.w,
            &mut self.out,
            &mut self.click_targets,
        );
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
                .iter()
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
                id: turn_group_id(idx),
                entries: ids,
            })
        })
        .collect()
}

/// Change-group ID of the turn at `turn_idx` (numbered over all turns, including
/// turns whose group is empty and therefore never requested).
pub fn turn_group_id(turn_idx: usize) -> String {
    format!("turn-{turn_idx}")
}

struct Turn<'a> {
    user: Option<&'a ChatEntry>,
    items: &'a [ChatEntry],
}

fn group_turns(entries: &[ChatEntry]) -> Vec<Turn<'_>> {
    let is_user = |e: &ChatEntry| matches!(e.body, ChatEntryBody::User { .. });
    // Skip leading non-visual setup entries so they don't create a phantom
    // empty turn ahead of the first user message.
    let start = entries
        .iter()
        .position(|e| {
            is_user(e)
                || matches!(
                    e.body,
                    ChatEntryBody::Assistant { .. }
                        | ChatEntryBody::Notice { .. }
                        | ChatEntryBody::Compaction { .. }
                        | ChatEntryBody::BranchSummary { .. }
                        | ChatEntryBody::BackendChange { .. }
                        | ChatEntryBody::ContextMoved { .. }
                        | ChatEntryBody::RunEnd { .. }
                )
        })
        .unwrap_or(entries.len());
    entries[start..]
        .chunk_by(|_, next| !is_user(next))
        .map(|chunk| match chunk.split_first() {
            Some((user, items)) if is_user(user) => Turn {
                user: Some(user),
                items,
            },
            _ => Turn {
                user: None,
                items: chunk,
            },
        })
        .collect()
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
    for entry in turn.items {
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

fn shorten_home_path(path: &str) -> String {
    if let Ok(home) = std::env::var("HOME") {
        let home = home.trim_end_matches('/');
        if !home.is_empty() {
            if path == home {
                return "~".to_owned();
            }
            if let Some(rest) = path.strip_prefix(home).and_then(|r| r.strip_prefix('/')) {
                return format!("~/{rest}");
            }
        }
    }
    path.to_owned()
}

fn format_relative_age(iso: &str) -> Option<String> {
    let parsed = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    let secs = (chrono::Utc::now() - parsed.with_timezone(&chrono::Utc)).num_seconds();
    if secs < 60 {
        return Some("now".to_owned());
    }
    let mins = secs / 60;
    if mins < 60 {
        return Some(format!("{mins}m"));
    }
    let hours = mins / 60;
    if hours < 24 {
        return Some(format!("{hours}h"));
    }
    let days = hours / 24;
    if days < 14 {
        return Some(format!("{days}d"));
    }
    if days < 60 {
        return Some(format!("{}w", days / 7));
    }
    Some(parsed.format("%b %-d").to_string())
}

fn pluralize(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

/// Simplified 10×6 (3 terminal rows via half-blocks) top-down circuit-beetle
/// logo inspired by Axome's icon (`src-tauri/icons/icon.svg`).
const AXOME_LOGO_PIXELS: [&str; 6] = [
    "...V.V.V..",
    ".V.UTTTTR.",
    "...USSSSR.",
    ".V.UTTTTR.",
    "...V.V.V..",
    "..........",
];
const AXOME_LOGO_WIDTH: usize = 10;

fn logo_pixel_color(ch: u8, palette: &Palette) -> Option<ratatui::style::Color> {
    use ratatui::style::Color;
    if palette.use_axome_rgb() {
        match ch {
            b'T' => Some(palette.accent_rgb()),        // primary carapace
            b'S' => Some(palette.accent_stripe_rgb()), // center stripe
            b'R' => Some(palette.accent_dim_rgb()),    // shaded rear edge
            b'V' => Some(Color::Rgb(124, 109, 99)),    // stone pins & antennae (#7c6d63)
            b'U' => Some(Color::Rgb(74, 64, 58)),      // dark visor (#4a403a)
            _ => None,
        }
    } else {
        match ch {
            b'T' => Some(Color::Cyan),
            b'S' | b'R' => Some(Color::Blue),
            b'V' | b'U' => Some(Color::DarkGray),
            _ => None,
        }
    }
}

fn axome_logo_rows(palette: &Palette) -> Vec<Vec<Span<'static>>> {
    use ratatui::style::Style;
    let mut rows = Vec::with_capacity(AXOME_LOGO_PIXELS.len() / 2);
    for [top_row, bot_row] in AXOME_LOGO_PIXELS.as_chunks::<2>().0 {
        let top = top_row.as_bytes();
        let bot = bot_row.as_bytes();
        let mut spans = Vec::with_capacity(AXOME_LOGO_WIDTH);
        for col in 0..AXOME_LOGO_WIDTH {
            let tc = logo_pixel_color(top[col], palette);
            let bc = logo_pixel_color(bot[col], palette);
            let span = match (tc, bc) {
                (None, None) => Span::raw(" "),
                (Some(t), None) => Span::styled("▀", Style::default().fg(t)),
                (None, Some(b)) => Span::styled("▄", Style::default().fg(b)),
                (Some(t), Some(b)) if t == b => Span::styled("█", Style::default().fg(t)),
                (Some(t), Some(b)) => Span::styled("▀", Style::default().fg(t).bg(b)),
            };
            spans.push(span);
        }
        rows.push(spans);
    }
    rows
}

fn render_welcome(
    state: &AppState,
    chat: &ChatState,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
    click_targets: &mut Vec<ClickTarget>,
) {
    let col_w = w.saturating_sub(4).min(78);
    let unicode = palette.caps.unicode;
    let show_logo = unicode && !palette.plain() && w >= 42;
    let info_left = if show_logo {
        2 + AXOME_LOGO_WIDTH + 2
    } else {
        2
    };
    out.push(Line::default());

    let mut info_rows: Vec<(Vec<Span<'static>>, Option<TranscriptAction>)> = Vec::new();

    // 1. Folder identity: basename + full checkout path (useful across worktrees).
    let folder_name = Path::new(&state.folder)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&state.folder);
    let short_path = shorten_home_path(&state.folder);
    let mut title_spans = vec![
        palette.accent(if unicode { "› " } else { "> " }),
        palette.bright(folder_name),
    ];
    if short_path != folder_name {
        let used = info_left + 2 + folder_name.len() + 2;
        let path_budget = w.saturating_sub(used + 2);
        if path_budget >= 8 {
            title_spans.push(Span::raw("  "));
            title_spans.push(palette.muted(truncate_str(&short_path, path_budget, Some("…"))));
        }
    }
    info_rows.push((title_spans, None));

    // 2. Live git snapshot (branch, working tree changes, upstream sync).
    if let Some(git) = state.git_brief.as_ref().filter(|g| g.is_repo) {
        let mut git_spans = vec![
            palette.muted(if unicode { "⎇ " } else { "git " }),
            palette.dim(git.branch.as_deref().unwrap_or("detached")),
        ];
        git_spans.push(palette.muted(" · "));
        if git.changed > 0 {
            git_spans.push(palette.warn(format!("{} changed", git.changed)));
            if git.additions > 0 {
                git_spans.push(Span::raw(" "));
                git_spans.push(palette.ok(format!("+{}", git.additions)));
            }
            if git.deletions > 0 {
                git_spans.push(Span::raw(" "));
                git_spans.push(palette.err(format!("-{}", git.deletions)));
            }
        } else {
            git_spans.push(palette.ok("clean"));
        }
        let ahead = git.ahead.unwrap_or(0);
        let behind = git.behind.unwrap_or(0);
        if ahead > 0 || behind > 0 {
            git_spans.push(palette.muted(" · "));
            if ahead > 0 {
                git_spans.push(
                    palette.accent_soft(format!("{}{ahead}", if unicode { "↑" } else { "+" })),
                );
            }
            if behind > 0 {
                if ahead > 0 {
                    git_spans.push(Span::raw(" "));
                }
                git_spans
                    .push(palette.warn(format!("{}{behind}", if unicode { "↓" } else { "-" })));
            }
        }
        info_rows.push((git_spans, None));
    }

    // 3. Compact loaded-workspace strip (only non-zero capabilities not already in chrome).
    let mut cap_items: Vec<Span<'static>> = Vec::new();
    let skills = chat.toolbox.skills.len();
    if skills > 0 {
        cap_items.push(palette.muted(pluralize(skills, "skill", "skills")));
    }
    let modes = chat.toolbox.modes.len();
    if modes > 0 {
        cap_items.push(palette.muted(pluralize(modes, "mode", "modes")));
    }
    let active_notes = state.notes.iter().filter(|n| !n.archived).count();
    if active_notes > 0 {
        cap_items.push(palette.muted(pluralize(active_notes, "note", "notes")));
    }
    if state
        .memory_bank
        .as_deref()
        .is_some_and(|b| !b.trim().is_empty())
    {
        cap_items.push(palette.muted("memory bank"));
    } else if state.memory_status.as_ref().is_some_and(|m| m.enabled) {
        cap_items.push(palette.muted("memory on"));
    }
    if !cap_items.is_empty() {
        info_rows.push((
            join_spans(cap_items, palette.muted(" · ")).spans,
            Some(TranscriptAction::OpenToolboxDrawer),
        ));
    }

    // Zip the 3-row Axome monospace logo to the left of the info rows.
    if show_logo {
        let logo_rows = axome_logo_rows(palette);
        let total_rows = logo_rows.len().max(info_rows.len());
        let mut info_iter = info_rows.into_iter();
        let blank_logo = " ".repeat(AXOME_LOGO_WIDTH);
        for row_i in 0..total_rows {
            let line_idx = out.len();
            let mut spans = vec![Span::raw("  ")];
            if let Some(logo) = logo_rows.get(row_i) {
                spans.extend(logo.iter().cloned());
            } else {
                spans.push(Span::raw(blank_logo.clone()));
            }
            if let Some((row_spans, action)) = info_iter.next() {
                spans.push(Span::raw("  "));
                spans.extend(row_spans);
                if let Some(action) = action {
                    click_targets.push(ClickTarget {
                        line_start: line_idx,
                        line_end: line_idx + 1,
                        action,
                    });
                }
            }
            out.push(Line::from(spans));
        }
    } else {
        for (row_spans, action) in info_rows {
            let line_idx = out.len();
            let mut spans = vec![Span::raw("  ")];
            spans.extend(row_spans);
            out.push(Line::from(spans));
            if let Some(action) = action {
                click_targets.push(ClickTarget {
                    line_start: line_idx,
                    line_end: line_idx + 1,
                    action,
                });
            }
        }
    }

    // Surface an actionable notice only when no model is configured yet.
    if chat.live.selected.model.is_none() {
        ensure_gap(out);
        let line_idx = out.len();
        out.push(Line::from(vec![
            Span::raw("  "),
            palette.warn("! No model selected · Ctrl+M to pick a model"),
        ]));
        click_targets.push(ClickTarget {
            line_start: line_idx,
            line_end: line_idx + 1,
            action: TranscriptAction::OpenModels,
        });
    }

    // Recent chats in this folder.
    let recent: Vec<_> = state
        .folder_chats()
        .filter(|s| {
            !s.done
                && s.session_id != chat.session_id
                && (s.title.as_deref().is_some_and(|t| !t.trim().is_empty())
                    || s.last_message.is_some()
                    || s.message_count.unwrap_or(0) > 0)
        })
        .collect();

    if !recent.is_empty() {
        let total = recent.len();
        out.push(Line::default());
        let hdr_idx = out.len();
        let right_hint = if total > 3 {
            format!("all {total} · Ctrl+S")
        } else {
            "Ctrl+S".to_owned()
        };
        let left_label = "Continue";
        let gap = col_w
            .saturating_sub(left_label.len() + right_hint.len())
            .max(2);
        out.push(Line::from(vec![
            Span::raw("  "),
            palette.dim(left_label),
            Span::raw(" ".repeat(gap)),
            palette.muted(right_hint),
        ]));
        click_targets.push(ClickTarget {
            line_start: hdr_idx,
            line_end: hdr_idx + 1,
            action: TranscriptAction::OpenSessions,
        });

        for session in recent.into_iter().take(3) {
            let row_idx = out.len();
            let raw_title = crate::state::chat_title(session);
            let age = session
                .updated_at
                .as_deref()
                .and_then(format_relative_age)
                .unwrap_or_default();
            let marker = palette.accent_soft(if unicode { "▸ " } else { "> " });
            // Inner row width: 2 spaces extra indent + 2-col marker + age + min 2-col gap.
            let title_budget = col_w.saturating_sub(4 + age.len() + 2).max(12);
            let title = truncate_str(raw_title, title_budget, Some("…"));
            let title_w = unicode_width::UnicodeWidthStr::width(title.as_str());
            let pad = col_w.saturating_sub(4 + title_w + age.len()).max(2);
            let mut spans = vec![Span::raw("    "), marker, Span::raw(title)];
            if !age.is_empty() {
                spans.push(Span::raw(" ".repeat(pad)));
                spans.push(palette.muted(age));
            }
            out.push(Line::from(spans));
            click_targets.push(ClickTarget {
                line_start: row_idx,
                line_end: row_idx + 1,
                action: TranscriptAction::ResumeSession(session.session_id.clone()),
            });
        }
    }

    out.push(Line::default());
}

#[allow(clippy::too_many_arguments)]
fn render_user_entry(
    entry: &ChatEntry,
    selected: bool,
    has_changes: bool,
    session_id: Option<&str>,
    folder: &Path,
    palette: &Palette,
    w: usize,
    max_img_rows: u16,
    images: &mut ImageStore,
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
            ChatSender::Board { team } => match team {
                Some(name) => format!("via #{name}"),
                None => "via Board".into(),
            },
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
            "Enter/e edit & branch · y copy · Space fold{files_hint}{sib_hint} · Esc back"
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

    let draw_inline_images = images.active();
    let mut user_images: Vec<(String, ImageSource<'_>)> = Vec::new();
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
                if draw_inline_images && is_image_path(Path::new(path)) {
                    let p = Path::new(path);
                    let full = if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        folder.join(p)
                    };
                    if full.is_file() {
                        let key = format!("file:{}", full.display());
                        user_images
                            .push((path.clone(), ImageSource::LocalPath { key, path: full }));
                    }
                }
            }
            ChatPart::Content { name, bytes } => {
                if draw_inline_images && is_image_path(Path::new(name)) {
                    user_images.push((
                        name.clone(),
                        ImageSource::Base64 {
                            key: Cow::Owned(hash_key("inline", bytes)),
                            data: Cow::Borrowed(bytes),
                        },
                    ));
                } else {
                    body.push_str(&format!("[file:{name}]"));
                }
            }
            ChatPart::Saved { url, image } => {
                if *image && draw_inline_images {
                    if let Some(sid) = session_id {
                        let label = url
                            .strip_prefix("local://")
                            .unwrap_or(url.as_str())
                            .to_owned();
                        user_images.push((
                            label,
                            ImageSource::SavedUrl {
                                key: format!("saved:{sid}:{url}"),
                                session_id: sid.to_owned(),
                                url: url.clone(),
                            },
                        ));
                    } else {
                        body.push_str(&format!("[img:{url}]"));
                    }
                } else {
                    let kind = if *image { "img" } else { "file" };
                    body.push_str(&format!("[{kind}:{url}]"));
                }
            }
        }
    }

    let body_trimmed = body.trim();
    if body_trimmed.is_empty() && !user_images.is_empty() {
        let labels: Vec<&str> = user_images.iter().map(|(l, _)| l.as_str()).collect();
        body = format!("▣ {}", labels.join(" · "));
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

    if !user_images.is_empty() {
        let max_cols = w.saturating_sub(4).min(usize::from(INLINE_MAX_COLS)).max(1) as u16;
        for (label, source) in &user_images {
            if !render_inline_image(
                source,
                label,
                2,
                max_cols,
                max_img_rows,
                palette,
                images,
                out,
            ) {
                ensure_gap(out);
                out.push(Line::from(vec![
                    Span::raw("  "),
                    palette.dim(format!("▣ {label}")),
                ]));
            }
        }
    }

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
fn render_inline_image(
    source: &ImageSource<'_>,
    label: &str,
    indent: usize,
    max_cols: u16,
    max_rows: u16,
    palette: &Palette,
    images: &mut ImageStore,
    out: &mut Vec<Line<'static>>,
) -> bool {
    let pad = " ".repeat(indent);
    match images.render(source, max_cols, max_rows) {
        ImageRender::Ready(img) => {
            ensure_gap(out);
            for line in img.lines {
                let mut spans = vec![Span::raw(pad.clone())];
                spans.extend(line.spans);
                out.push(Line::from(spans));
            }
            let caption = if label.is_empty() {
                format!("▣ {}×{}", img.width_px, img.height_px)
            } else {
                format!("▣ {label} · {}×{}", img.width_px, img.height_px)
            };
            out.push(Line::from(vec![Span::raw(pad), palette.dim(caption)]));
            true
        }
        ImageRender::Pending => {
            ensure_gap(out);
            let caption = if label.is_empty() {
                "▣ loading image…".to_owned()
            } else {
                format!("▣ {label} (loading…)")
            };
            out.push(Line::from(vec![Span::raw(pad), palette.dim(caption)]));
            true
        }
        ImageRender::Unavailable => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_tool_images(
    content: &[ChatContent],
    call_label: &str,
    indent: usize,
    palette: &Palette,
    w: usize,
    max_img_rows: u16,
    images: &mut ImageStore,
    out: &mut Vec<Line<'static>>,
) {
    if !images.active() {
        return;
    }
    let max_cols = w
        .saturating_sub(indent + 2)
        .min(usize::from(INLINE_MAX_COLS))
        .max(1) as u16;
    for item in content {
        if let ChatContent::Image { mime_type, data } = item {
            let source = ImageSource::Base64 {
                key: Cow::Owned(hash_key("tool", data)),
                data: Cow::Borrowed(data),
            };
            let label = if call_label.is_empty() {
                mime_type.clone()
            } else if call_label
                .split_whitespace()
                .last()
                .is_some_and(|tok| is_image_path(Path::new(tok)))
            {
                call_label.to_owned()
            } else {
                format!("{call_label} · {mime_type}")
            };
            render_inline_image(
                &source,
                &label,
                indent,
                max_cols,
                max_img_rows,
                palette,
                images,
                out,
            );
        }
    }
}

fn render_folded_turn_tool_images(
    turn: &Turn<'_>,
    palette: &Palette,
    w: usize,
    max_img_rows: u16,
    images: &mut ImageStore,
    out: &mut Vec<Line<'static>>,
) {
    let mut call_labels: HashMap<&str, String> = HashMap::new();
    for entry in turn.items {
        if let ChatEntryBody::Assistant { blocks, .. } = &entry.body {
            for block in blocks {
                if let ChatBlock::ToolCall {
                    id,
                    name,
                    arguments,
                    ..
                } = block
                {
                    call_labels.insert(id.as_str(), summarize_tool_call(name, arguments));
                }
            }
        }
    }
    for entry in turn.items {
        if let ChatEntryBody::ToolResult {
            call_id, content, ..
        } = &entry.body
        {
            if content
                .iter()
                .any(|c| matches!(c, ChatContent::Image { .. }))
            {
                let label = call_labels
                    .get(call_id.as_str())
                    .map(String::as_str)
                    .unwrap_or("");
                render_tool_images(content, label, 2, palette, w, max_img_rows, images, out);
            }
        }
    }
}

impl Writer<'_> {
    /// Renders one assistant message's blocks. Text after the last tool call of
    /// the final message is the answer, preceded by the turn's pending card.
    fn assistant_blocks(
        &mut self,
        blocks: &[ChatBlock],
        work_folded: bool,
        work_indent: usize,
        is_final_assistant: bool,
        card: &mut Option<PendingCard<'_>>,
    ) {
        let (palette, w) = (self.palette, self.w);
        let fold_level = self.state.fold_level;
        let answer_start = answer_start(blocks);
        let work_pad = " ".repeat(work_indent);
        let child_pad = " ".repeat(work_indent + 2);

        for (idx, block) in blocks.iter().enumerate() {
            let is_after_last_call = idx >= answer_start;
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
                    self.out.push(Line::from(vec![
                        Span::raw(work_pad.clone()),
                        palette.muted("💭"),
                        Span::raw(" "),
                        palette.dim(format!("Thought: {preview}")),
                    ]));
                    if show_body && !*redacted && !text.trim().is_empty() {
                        for line in text.lines().take(24) {
                            for wrapped in wrap_text(line, w.saturating_sub(work_indent + 4)) {
                                self.out.push(Line::from(vec![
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
                        self.flush_card(card);
                        ensure_gap(&mut self.out);
                        self.answer(trimmed);
                    } else if !work_folded {
                        // Step narration line before tool calls.
                        let first = first_line_preview(trimmed, w.saturating_sub(work_indent + 4));
                        self.out.push(Line::from(vec![
                            Span::raw(work_pad.clone()),
                            palette.accent_soft("│"),
                            Span::raw(" "),
                            Span::raw(first),
                        ]));
                        if fold_level != FoldLevel::Folded && trimmed.contains('\n') {
                            self.rich.append(trimmed, w, work_indent + 2, &mut self.out);
                        }
                    }
                }
                ChatBlock::ToolCall {
                    id,
                    name,
                    arguments,
                    partial,
                } => self.tool_call(id, name, arguments, *partial, work_indent, work_folded),
            }
        }
    }

    /// One clickable tool call row with nested progress, then its output (a box
    /// when expanded, a live tail while running) and images. Inside folded
    /// finished work (`work_folded`) only blocked calls still render.
    fn tool_call(
        &mut self,
        id: &str,
        name: &str,
        arguments: &serde_json::Value,
        partial: bool,
        indent: usize,
        work_folded: bool,
    ) {
        let (state, chat, palette, w) = (self.state, self.chat, self.palette, self.w);
        let result = self.results.get(id).and_then(|entry| match &entry.body {
            ChatEntryBody::ToolResult {
                content,
                details,
                is_error,
                duration_ms,
                deliverables,
                ..
            } => Some((
                content.as_slice(),
                details.as_ref(),
                *is_error,
                *duration_ms,
                deliverables,
            )),
            _ => None,
        });
        let is_blocked = result.is_some_and(|(_, details, is_error, ..)| {
            is_error
                && details.is_some_and(|d| {
                    d.get("blocked").and_then(|v| v.as_bool()).unwrap_or(false)
                        || d.get("policy").is_some()
                })
        });
        if work_folded && !is_blocked {
            return;
        }
        let start_line = self.out.len();
        let running = chat.live.tools.iter().find(|t| t.call_id == id);
        let summary = summarize_tool_call(name, arguments);

        let (glyph, meta, is_err) = match result {
            Some((_, details, is_error, duration_ms, deliverables)) => {
                let dur = duration_ms.map(format_duration_ms).unwrap_or_default();
                let extra = tool_result_extra(name, details, deliverables);
                let glyph = if is_blocked {
                    palette.warn("⊘")
                } else if is_error {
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
                (glyph, parts.join(" · "), is_error)
            }
            None if partial => (palette.accent("◌"), "streaming args…".to_owned(), false),
            None => (palette.accent("●"), "running…".to_owned(), false),
        };

        let mut row_spans = vec![
            Span::raw(" ".repeat(indent)),
            glyph,
            Span::raw(" "),
            if is_err {
                palette.err(summary)
            } else {
                palette.dim(summary)
            },
        ];
        if let Some(o) = chat.tool_origins.get(name) {
            row_spans.push(Span::raw(" "));
            row_spans.push(palette.muted(format!("[{o}]")));
        }
        if !meta.is_empty() {
            row_spans.push(Span::raw("  "));
            row_spans.push(palette.muted(meta));
        }
        self.out.push(Line::from(row_spans));

        // Codemode live nested-call strip.
        if let Some(np) = chat.live.nested_calls.iter().find(|n| n.root_call_id == id) {
            let mut spans = vec![
                Span::raw(" ".repeat(indent + 2)),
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
            self.out.push(Line::from(spans));
        }

        // Finished output when the result arrived, otherwise the running output.
        let output = match result {
            Some((content, details, is_error, ..)) => Some((content, details, is_error, true)),
            None => running.map(|run| (run.output.as_slice(), run.details.as_ref(), false, false)),
        };
        if let Some((content, details, is_error, finished)) = output {
            let expanded = state.fold_level == FoldLevel::OpenAll
                || state.toggled_calls.contains(id)
                || is_blocked;
            if expanded {
                render_tool_output_box(
                    content,
                    details,
                    is_error,
                    state.nested_calls.get(id),
                    self.images.active(),
                    indent + 2,
                    palette,
                    w,
                    &mut self.out,
                );
            } else if !finished {
                render_output_tail(text_chunks(content), indent + 2, palette, w, &mut self.out);
            }
            render_tool_images(
                content,
                "",
                indent + 2,
                palette,
                w,
                self.max_img_rows,
                self.images,
                &mut self.out,
            );
        }

        self.click_targets.push(ClickTarget {
            line_start: start_line,
            line_end: self.out.len(),
            action: TranscriptAction::ToggleCall(id.to_owned()),
        });
    }

    /// Appends an answer body indented by two cells and registers each fenced
    /// code block header row as a copy target for the block's original source.
    fn answer(&mut self, markdown: &str) {
        let base = self.out.len();
        for block in self.rich.append(markdown, self.w, 2, &mut self.out) {
            let label = if block.lang.is_empty() {
                "code block".to_owned()
            } else {
                format!("{} code", block.lang)
            };
            let line = base + block.header_line;
            self.click_targets.push(ClickTarget {
                line_start: line,
                line_end: line + 1,
                action: TranscriptAction::CopyText {
                    label,
                    text: block.code,
                },
            });
        }
    }
}

/// Index of the first block of an assistant answer: everything after the last
/// tool call (all blocks when there is none).
fn answer_start(blocks: &[ChatBlock]) -> usize {
    blocks
        .iter()
        .rposition(|b| matches!(b, ChatBlock::ToolCall { .. }))
        .map_or(0, |idx| idx + 1)
}

/// Extracts the final assistant answer text (text blocks after the last tool call).
fn assistant_final_text(blocks: &[ChatBlock]) -> String {
    let parts: Vec<&str> = blocks[answer_start(blocks)..]
        .iter()
        .filter_map(|block| match block {
            ChatBlock::Text { text } => Some(text.trim()).filter(|t| !t.is_empty()),
            _ => None,
        })
        .collect();
    parts.join("\n\n")
}

/// The latest nonempty assistant answer among `entries`, scanning backwards so
/// a newest reply without answer text falls back to older ones.
pub fn last_reply(entries: &[ChatEntry]) -> Option<String> {
    entries.iter().rev().find_map(|entry| {
        let ChatEntryBody::Assistant { blocks, .. } = &entry.body else {
            return None;
        };
        let reply = assistant_final_text(blocks);
        (!reply.is_empty()).then_some(reply)
    })
}

/// Returns copyable text for the turn anchored at `user_entry_id`: prefers the
/// turn's final assistant reply, falling back to the user prompt text.
pub fn turn_copy_text(
    entries: &[ChatEntry],
    user_entry_id: &str,
) -> Option<(&'static str, String)> {
    let turns = group_turns(entries);
    let turn = turns
        .into_iter()
        .find(|t| t.user.is_some_and(|u| u.id == user_entry_id))?;
    if let Some(reply) = last_reply(turn.items) {
        return Some(("turn reply", reply));
    }
    if let Some(user) = turn.user {
        if let ChatEntryBody::User { parts, .. } = &user.body {
            let text: String = parts
                .iter()
                .filter_map(|p| match p {
                    ChatPart::Text { text } | ChatPart::Paste { text } => Some(text.as_str()),
                    ChatPart::File { path } => Some(path.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(("user message", trimmed.to_owned()));
            }
        }
    }
    None
}

enum LiveStepItem<'a> {
    Thinking {
        text: &'a str,
        redacted: bool,
    },
    ToolCall {
        id: &'a str,
        name: &'a str,
        arguments: &'a serde_json::Value,
        partial: bool,
    },
    JobWake(&'a ChatNotice),
    RunningTool(&'a ChatToolRun),
}

struct LiveStep<'a> {
    title: String,
    call_count: usize,
    items: Vec<LiveStepItem<'a>>,
}

fn clean_step_title(text: &str, max_w: usize) -> String {
    let line = first_line_preview(text, max_w + 16);
    let stripped = line
        .trim_start_matches(['#', '-', '*', '>', ' '])
        .replace("**", "")
        .replace('`', "");
    first_line_preview(stripped.trim(), max_w)
}

fn push_live_blocks<'a>(
    blocks: &'a [ChatBlock],
    is_streaming: bool,
    title_max: usize,
    steps: &mut Vec<LiveStep<'a>>,
    seen_tool_ids: &mut HashSet<&'a str>,
    trailing_answer: &mut Vec<&'a str>,
) {
    let answer_start = answer_start(blocks);
    for (idx, block) in blocks.iter().enumerate() {
        let after_last_call = idx >= answer_start;
        match block {
            ChatBlock::Text { text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if is_streaming && after_last_call {
                    trailing_answer.push(trimmed);
                } else {
                    steps.push(LiveStep {
                        title: clean_step_title(trimmed, title_max),
                        call_count: 0,
                        items: Vec::new(),
                    });
                }
            }
            ChatBlock::Thinking { text, redacted } => {
                if steps.is_empty() {
                    let preview = if *redacted {
                        "Thinking".to_owned()
                    } else {
                        let clean = clean_step_title(text, title_max);
                        if clean.is_empty() {
                            "Thinking".to_owned()
                        } else {
                            clean
                        }
                    };
                    steps.push(LiveStep {
                        title: preview,
                        call_count: 0,
                        items: Vec::new(),
                    });
                }
                steps
                    .last_mut()
                    .unwrap()
                    .items
                    .push(LiveStepItem::Thinking {
                        text,
                        redacted: *redacted,
                    });
            }
            ChatBlock::ToolCall {
                id,
                name,
                arguments,
                partial,
            } => {
                seen_tool_ids.insert(id.as_str());
                if steps.is_empty() {
                    steps.push(LiveStep {
                        title: summarize_tool_call(name, arguments),
                        call_count: 0,
                        items: Vec::new(),
                    });
                }
                let step = steps.last_mut().unwrap();
                step.call_count += 1;
                step.items.push(LiveStepItem::ToolCall {
                    id,
                    name,
                    arguments,
                    partial: *partial,
                });
            }
        }
    }
}

impl Writer<'_> {
    /// Renders an in-progress turn with live step folding (earlier steps
    /// collapse to `▸ title · N calls`, active step stays open) and a rolling
    /// output tail on actively running tools.
    fn live_turn(&mut self, turn_idx: usize, turn: &Turn<'_>) {
        let (state, chat, palette, w) = (self.state, self.chat, self.palette, self.w);
        let mut steps: Vec<LiveStep<'_>> = Vec::new();
        let mut standalone_notices: Vec<&ChatNotice> = Vec::new();
        let mut seen_tool_ids: HashSet<&str> = HashSet::new();
        let mut trailing_answer: Vec<&str> = Vec::new();
        let title_max = w.saturating_sub(24).max(20);

        let last_assistant_idx = turn
            .items
            .iter()
            .rposition(|e| matches!(e.body, ChatEntryBody::Assistant { .. }));
        for (item_idx, entry) in turn.items.iter().enumerate() {
            match &entry.body {
                ChatEntryBody::Assistant { blocks, .. } => {
                    let is_trailing = Some(item_idx) == last_assistant_idx
                        && chat.streaming.is_none()
                        && chat.live.tools.is_empty();
                    push_live_blocks(
                        blocks,
                        is_trailing,
                        title_max,
                        &mut steps,
                        &mut seen_tool_ids,
                        &mut trailing_answer,
                    );
                }
                ChatEntryBody::Notice { notice } => {
                    if matches!(notice, ChatNotice::JobWake { .. }) {
                        if steps.is_empty() {
                            steps.push(LiveStep {
                                title: "Background update".to_owned(),
                                call_count: 0,
                                items: Vec::new(),
                            });
                        }
                        steps
                            .last_mut()
                            .unwrap()
                            .items
                            .push(LiveStepItem::JobWake(notice));
                    } else {
                        standalone_notices.push(notice);
                    }
                }
                _ => {}
            }
        }

        if let Some(streaming) = chat.streaming.as_ref() {
            push_live_blocks(
                streaming,
                true,
                title_max,
                &mut steps,
                &mut seen_tool_ids,
                &mut trailing_answer,
            );
        }

        // Include any live tools whose call_id hasn't appeared in blocks yet.
        for tool in &chat.live.tools {
            if !seen_tool_ids.contains(tool.call_id.as_str()) {
                if steps.is_empty() {
                    steps.push(LiveStep {
                        title: summarize_tool_call(&tool.name, &tool.arguments),
                        call_count: 0,
                        items: Vec::new(),
                    });
                }
                let step = steps.last_mut().unwrap();
                step.call_count += 1;
                step.items.push(LiveStepItem::RunningTool(tool));
            }
        }

        if !steps.is_empty() {
            ensure_gap(&mut self.out);
            let total = steps.len();
            for (step_idx, step) in steps.iter().enumerate() {
                let is_active = step_idx + 1 == total;
                let default_folded = !is_active && state.fold_level == FoldLevel::Folded;
                let folded = if state.toggled_steps.contains(&(turn_idx, step_idx)) {
                    !default_folded
                } else {
                    default_folded
                };
                let hdr_line = self.out.len();
                if folded {
                    let calls = if step.call_count > 0 {
                        format!(
                            " · {} call{}",
                            step.call_count,
                            if step.call_count == 1 { "" } else { "s" }
                        )
                    } else {
                        String::new()
                    };
                    self.out.push(Line::from(vec![
                        Span::raw("  "),
                        palette.dim(format!("▸ {}{calls}", step.title)),
                    ]));
                } else {
                    self.out.push(Line::from(vec![
                        Span::raw("  "),
                        palette.accent_soft("▾"),
                        Span::raw(" "),
                        if is_active {
                            Span::raw(step.title.clone())
                        } else {
                            palette.dim(step.title.clone())
                        },
                    ]));
                }
                self.click_targets.push(ClickTarget {
                    line_start: hdr_line,
                    line_end: self.out.len(),
                    action: TranscriptAction::ToggleStep(turn_idx, step_idx),
                });

                if folded {
                    continue;
                }

                for item in &step.items {
                    match item {
                        LiveStepItem::Thinking { text, redacted } => {
                            let preview = if *redacted {
                                "(redacted thinking)".to_owned()
                            } else {
                                first_line_preview(text, w.saturating_sub(18))
                            };
                            self.out.push(Line::from(vec![
                                Span::raw("    "),
                                palette.muted("💭"),
                                Span::raw(" "),
                                palette.dim(format!("Thought: {preview}")),
                            ]));
                        }
                        LiveStepItem::JobWake(notice) => {
                            render_notice(notice, palette, w, 4, &mut self.out);
                        }
                        LiveStepItem::RunningTool(tool) => {
                            render_running_tool_row(
                                tool,
                                &chat.live.nested_calls,
                                &chat.tool_origins,
                                4,
                                palette,
                                w,
                                &mut self.out,
                            );
                        }
                        LiveStepItem::ToolCall {
                            id,
                            name,
                            arguments,
                            partial,
                        } => self.tool_call(id, name, arguments, *partial, 4, false),
                    }
                }
            }
        }

        for notice in standalone_notices {
            ensure_gap(&mut self.out);
            render_notice(notice, palette, w, 2, &mut self.out);
        }

        if !trailing_answer.is_empty() {
            ensure_gap(&mut self.out);
            self.answer(&trailing_answer.join("\n\n"));
        }
    }
}

/// Live output tails show this many trailing nonblank lines.
const LIVE_TOOL_TAIL_LINES: usize = 5;

/// The text chunks of tool output, skipping images.
fn text_chunks(content: &[ChatContent]) -> impl DoubleEndedIterator<Item = &str> {
    content.iter().filter_map(|item| match item {
        ChatContent::Text { text } => Some(text.as_str()),
        ChatContent::Image { .. } => None,
    })
}

/// The last [`LIVE_TOOL_TAIL_LINES`] nonblank lines (ends trimmed) across
/// `chunks`, in display order. Scans backwards from the end, so long output is
/// never collected whole; it is still linear when fewer lines qualify.
fn output_tail<'a>(chunks: impl DoubleEndedIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut tail: Vec<&str> = chunks
        .rev()
        .flat_map(|chunk| chunk.lines().rev())
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .take(LIVE_TOOL_TAIL_LINES)
        .collect();
    tail.reverse();
    tail
}

/// Renders the live output tail of a running tool or shell run as compact
/// `│ line` rows at `indent`.
fn render_output_tail<'a>(
    chunks: impl DoubleEndedIterator<Item = &'a str>,
    indent: usize,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let pad = " ".repeat(indent);
    let avail = w.saturating_sub(indent + 3).max(12);
    for line in output_tail(chunks) {
        out.push(Line::from(vec![
            Span::raw(pad.clone()),
            palette.border("│"),
            Span::raw(" "),
            palette.muted(first_line_preview(line, avail)),
        ]));
    }
}

fn render_local_shell_run(
    idx: usize,
    run: &crate::state::LocalShellRun,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
    click_targets: &mut Vec<ClickTarget>,
) {
    let hdr_line = out.len();
    let cmd_preview = first_line_preview(&run.command, w.saturating_sub(32).max(16));
    let mut header = vec![Span::raw("  ")];
    if run.running {
        header.push(palette.accent("●"));
        header.push(Span::raw(" "));
        header.push(palette.accent_soft(format!("$ {cmd_preview}")));
        header.push(Span::raw("  "));
        header.push(palette.muted("running…"));
    } else {
        let caret = if run.collapsed { "▸" } else { "▾" };
        header.push(palette.dim(caret));
        header.push(Span::raw(" "));
        header.push(palette.accent_soft(format!("$ {cmd_preview}")));
        header.push(Span::raw("  "));
        match run.exit_code {
            Some(0) => header.push(palette.ok("✓ 0")),
            Some(code) => header.push(palette.err(format!("✗ {code}"))),
            None => header.push(palette.warn("stopped")),
        }
        let dur = format_duration_ms(run.duration_ms);
        header.push(palette.muted(format!(" · {dur}")));
        if run.attach {
            header.push(palette.muted(" · attached"));
        }
    }
    out.push(Line::from(header));
    click_targets.push(ClickTarget {
        line_start: hdr_line,
        line_end: out.len(),
        action: TranscriptAction::ToggleShell(idx),
    });

    if run.running {
        render_output_tail(std::iter::once(run.output.as_str()), 4, palette, w, out);
    } else if !run.collapsed {
        let lines: Vec<&str> = run.output.lines().collect();
        let max_lines = 24;
        for line in lines.iter().take(max_lines) {
            for wrapped in wrap_text(line, w.saturating_sub(7).max(12)) {
                out.push(Line::from(vec![
                    Span::raw("    "),
                    palette.border("│"),
                    Span::raw(" "),
                    palette.muted(wrapped),
                ]));
            }
        }
        if lines.len() > max_lines {
            out.push(Line::from(vec![
                Span::raw("    "),
                palette.border("│"),
                Span::raw(" "),
                palette.dim(format!("… {} more lines", lines.len() - max_lines)),
            ]));
        }
    }
}

fn render_running_tool_row(
    tool: &ChatToolRun,
    nested_live: &[axome_protocol::chat::ChatNestedProgress],
    tool_origins: &std::collections::BTreeMap<String, String>,
    indent: usize,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let pad = " ".repeat(indent);
    let child_pad = " ".repeat(indent + 2);
    let summary = summarize_tool_call(&tool.name, &tool.arguments);
    let mut row = vec![
        Span::raw(pad),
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
        let mut spans = vec![Span::raw(format!("{child_pad}codemode: "))];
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

    render_output_tail(text_chunks(&tool.output), indent + 2, palette, w, out);
}

#[allow(clippy::too_many_arguments)]
fn render_tool_output_box(
    content: &[ChatContent],
    details: Option<&serde_json::Value>,
    is_error: bool,
    nested_calls: Option<&Vec<axome_protocol::chat::ChatNestedToolCall>>,
    hide_image_tags: bool,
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
                if !hide_image_tags {
                    text.push_str(&format!("[image: {mime_type}]\n"));
                }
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
                request_id: None,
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
            ChatEntry {
                id: "r0".into(),
                timestamp: String::new(),
                body: ChatEntryBody::ToolResult {
                    call_id: "c0".into(),
                    tool_name: "read".into(),
                    content: Vec::new(),
                    details: None,
                    is_error: false,
                    duration_ms: None,
                    deliverables: Vec::new(),
                },
            },
            ChatEntry {
                id: "n0".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Notice {
                    notice: ChatNotice::Host { text: "hi".into() },
                },
            },
            ChatEntry {
                id: "m0".into(),
                timestamp: String::new(),
                body: ChatEntryBody::ModeChange {
                    mode: None,
                    accepted: None,
                },
            },
            user_entry("u1", "first", None),
            user_entry("u2", "second", Some("u1")),
        ];
        let turns = group_turns(&entries);
        let shape: Vec<(Option<&str>, Vec<&str>)> = turns
            .iter()
            .map(|t| {
                (
                    t.user.map(|e| e.id.as_str()),
                    t.items.iter().map(|e| e.id.as_str()).collect(),
                )
            })
            .collect();
        // Leading setup and the orphan result are skipped; the first visible
        // entry opens a userless turn that keeps later setup.
        assert_eq!(
            shape,
            vec![
                (None, vec!["n0", "m0"]),
                (Some("u1"), vec![]),
                (Some("u2"), vec![]),
            ]
        );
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
        let rich = MarkdownRenderer::new(palette);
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
                    failure: None,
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
                    failure: None,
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

        let mut images = ImageStore::for_tests(false, false);
        let rendered = render_transcript(&state, &palette, &rich, 100, 40, &mut images);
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

    #[test]
    fn live_turn_folds_prior_steps_and_tails_active_tool_output() {
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{ChatServiceTier, ChatThinking, ChatUsage};

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let mut state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.running = true;
        chat.entries = vec![
            user_entry("u1", "run checks", None),
            ChatEntry {
                id: "a1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks: vec![
                        ChatBlock::Text {
                            text: "Inspecting Cargo.toml".into(),
                        },
                        ChatBlock::ToolCall {
                            id: "c1".into(),
                            name: "read".into(),
                            arguments: serde_json::json!({ "path": "Cargo.toml" }),
                            partial: false,
                        },
                    ],
                    model: "m".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: Some(ChatThinking::Medium),
                    duration_ms: Some(100),
                    stop_reason: ChatStopReason::ToolUse,
                    error: None,
                    setup: None,
                    usage: ChatUsage {
                        input: 0,
                        output: 0,
                        cache_read: 0,
                        cache_write: 0,
                        total_tokens: 0,
                        cost: None,
                        cost_billed: false,
                    },
                    failure: None,
                },
            },
        ];
        chat.streaming = Some(vec![
            ChatBlock::Text {
                text: "Running test suite".into(),
            },
            ChatBlock::ToolCall {
                id: "c2".into(),
                name: "bash".into(),
                arguments: serde_json::json!({ "command": "cargo test" }),
                partial: false,
            },
        ]);
        chat.live.tools = vec![ChatToolRun {
            call_id: "c2".into(),
            name: "bash".into(),
            arguments: serde_json::json!({ "command": "cargo test" }),
            output: vec![ChatContent::Text {
                text: "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\n".into(),
            }],
            details: None,
        }];
        state.chat = Some(chat);

        let mut images = ImageStore::for_tests(false, false);
        let rendered = render_transcript(&state, &palette, &rich, 100, 40, &mut images);
        let texts: Vec<String> = rendered
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();

        // Step 0 folded into a 1-line summary; Step 1 open with active tool and 5-line rolling tail.
        assert!(texts
            .iter()
            .any(|t| t.contains("▸ Inspecting Cargo.toml · 1 call")));
        assert!(texts.iter().any(|t| t.contains("▾ Running test suite")));
        assert!(!texts.iter().any(|t| t.contains("line 2")));
        assert!(texts.iter().any(|t| t.contains("│ line 3")));
        assert!(texts.iter().any(|t| t.contains("│ line 7")));
    }

    #[test]
    fn code_block_header_registers_copy_target() {
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{ChatServiceTier, ChatThinking, ChatUsage};

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let mut state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.running = false;
        chat.entries = vec![
            user_entry("u1", "show rust", None),
            ChatEntry {
                id: "a1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks: vec![ChatBlock::Text {
                        text: "Here you go:\n\n```rust\nfn main() {}\n```".into(),
                    }],
                    model: "m".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: Some(ChatThinking::Off),
                    duration_ms: Some(10),
                    stop_reason: ChatStopReason::Stop,
                    error: None,
                    setup: None,
                    usage: ChatUsage {
                        input: 0,
                        output: 0,
                        cache_read: 0,
                        cache_write: 0,
                        total_tokens: 0,
                        cost: None,
                        cost_billed: false,
                    },
                    failure: None,
                },
            },
        ];
        state.chat = Some(chat);

        let mut images = ImageStore::for_tests(false, false);
        let rendered = render_transcript(&state, &palette, &rich, 80, 40, &mut images);
        assert!(rendered.click_targets.iter().any(|t| matches!(
            &t.action,
            TranscriptAction::CopyText { label, text } if label == "rust code" && text == "fn main() {}"
        )));
    }

    #[test]
    fn transcript_renders_user_and_tool_images_when_active_and_falls_back_when_off() {
        use crate::images::{hash_key, prepare_image_base64, ImageStore};
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{ChatServiceTier, ChatThinking, ChatUsage};
        use base64::Engine as _;

        let img = image::RgbaImage::from_pixel(90, 54, image::Rgba([80, 200, 120, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let mut state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.running = false;
        chat.entries = vec![
            ChatEntry {
                id: "u1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::User {
                    parts: vec![
                        ChatPart::Text {
                            text: "check this screenshot".into(),
                        },
                        ChatPart::Content {
                            name: "ui.png".into(),
                            bytes: b64.clone(),
                        },
                    ],
                    from: None,
                    keywords: Vec::new(),
                    siblings: Vec::new(),
                    anchor: None,
                    request_id: None,
                },
            },
            ChatEntry {
                id: "a1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks: vec![ChatBlock::ToolCall {
                        id: "c1".into(),
                        name: "read".into(),
                        arguments: serde_json::json!({ "path": "screen.png" }),
                        partial: false,
                    }],
                    model: "m".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: Some(ChatThinking::Off),
                    duration_ms: Some(12),
                    stop_reason: ChatStopReason::Stop,
                    error: None,
                    setup: None,
                    usage: ChatUsage {
                        input: 0,
                        output: 0,
                        cache_read: 0,
                        cache_write: 0,
                        total_tokens: 0,
                        cost: None,
                        cost_billed: false,
                    },
                    failure: None,
                },
            },
            ChatEntry {
                id: "r1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::ToolResult {
                    call_id: "c1".into(),
                    tool_name: "read".into(),
                    content: vec![ChatContent::Image {
                        mime_type: "image/png".into(),
                        data: b64.clone(),
                    }],
                    details: None,
                    is_error: false,
                    duration_ms: Some(5),
                    deliverables: Vec::new(),
                },
            },
        ];
        state.chat = Some(chat);

        let mut store = ImageStore::for_tests(true, true);
        let prepared = prepare_image_base64(&b64);
        store.install_prepared(hash_key("inline", &b64), prepared.clone());
        store.install_prepared(hash_key("tool", &b64), prepared);
        store.begin_frame();

        let rendered = render_transcript(&state, &palette, &rich, 100, 40, &mut store);
        store.finish_frame();
        let joined: String = rendered
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("▣ ui.png · 90×54"));
        assert!(joined.contains("▣ Read screen.png · 90×54"));
        assert!(joined.contains('\u{10EEEE}'));
        // Never produce consecutive blank lines and always leave a gap between
        // Worked for and the tool image below it.
        let line_strs: Vec<String> = rendered
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(!line_strs
            .windows(2)
            .any(|pair| pair[0].is_empty() && pair[1].is_empty()));
        let worked_idx = line_strs
            .iter()
            .position(|l| l.contains("▸ Worked for"))
            .unwrap();
        assert!(line_strs[worked_idx + 1].is_empty());

        let seq = store.take_sequences();
        assert!(seq.contains("a=t,f=100,q=2,i="));
        assert!(seq.contains("a=p,U=1,q=2,i="));

        // With inline images disabled, falls back cleanly to text tags without placeholder cells.
        store.set_enabled(false);
        state.fold_level = FoldLevel::OpenAll;
        let rendered_off = render_transcript(&state, &palette, &rich, 100, 40, &mut store);
        let joined_off: String = rendered_off
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!joined_off.contains('\u{10EEEE}'));
        assert!(joined_off.contains("[file:ui.png]"));
        assert!(joined_off.contains("[image: image/png]"));
    }

    #[test]
    fn welcome_screen_shows_git_capabilities_and_clickable_recent_sessions_without_chrome_duplication(
    ) {
        use axome_protocol::{
            chat::{ChatModeInfo, ChatSkillInfo},
            git::GitBrief,
            session::ChatRow,
        };

        let palette = Palette {
            caps: crate::theme::TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: crate::theme::ColorDepth::TrueColor,
            },
            mode: crate::theme::ThemeMode::Axome,
            folder_tone: None,
        };
        let rich = MarkdownRenderer::new(palette);
        let mut state = AppState::new("/repo/worktrees/cli-ergonomics/axome".into());
        let mut chat = crate::state::test_chat();
        chat.live.selected.model = Some("zebes/qwen4-35b".into());
        chat.toolbox.skills.push(ChatSkillInfo {
            name: "review".into(),
            description: "Review code".into(),
            path: "/tmp/review/SKILL.md".into(),
            model_invocable: true,
            argument_hint: None,
        });
        chat.toolbox.modes.push(ChatModeInfo {
            name: "plan".into(),
            description: "Plan".into(),
            argument_hint: None,
            model_invocable: true,
            model: None,
            tools_allow: None,
            tools_deny: Vec::new(),
            bash_read_only: true,
            writes: None,
            result_reviewed: None,
            path: None,
            plan: true,
        });
        state.git_brief = Some(GitBrief {
            is_repo: true,
            branch: Some("feat/cli-ergonomics".into()),
            changed: 4,
            additions: 120,
            deletions: 18,
            ahead: Some(2),
            behind: None,
        });
        state.memory_bank = Some("remembered context".into());
        let now = chrono::Utc::now();
        state.chats = vec![
            ChatRow {
                folder_path: state.folder.clone(),
                folder_exists: true,
                unseen_run_id: None,
                last_run: None,
                session_id: chat.session_id.clone(),
                title: Some("Current Empty".into()),
                icon: None,
                last_message: None,
                message_count: Some(0),
                updated_at: Some(now.to_rfc3339()),
                model: None,
                done: false,
            },
            ChatRow {
                folder_path: state.folder.clone(),
                folder_exists: true,
                unseen_run_id: None,
                last_run: None,
                session_id: "sess-old".into(),
                title: Some("Done thread".into()),
                icon: None,
                last_message: None,
                message_count: Some(4),
                updated_at: Some(now.to_rfc3339()),
                model: None,
                done: true,
            },
            ChatRow {
                folder_path: state.folder.clone(),
                folder_exists: true,
                unseen_run_id: None,
                last_run: None,
                session_id: "sess-recent".into(),
                title: Some("Polish CLI welcome".into()),
                icon: None,
                last_message: None,
                message_count: Some(6),
                updated_at: Some((now - chrono::Duration::minutes(15)).to_rfc3339()),
                model: None,
                done: false,
            },
            ChatRow {
                folder_path: state.folder.clone(),
                folder_exists: true,
                unseen_run_id: None,
                last_run: None,
                session_id: "sess-older".into(),
                title: Some("Main architecture".into()),
                icon: None,
                last_message: None,
                message_count: Some(12),
                updated_at: Some((now - chrono::Duration::days(2)).to_rfc3339()),
                model: None,
                done: false,
            },
        ];
        state.chat = Some(chat);

        let mut store = ImageStore::for_tests(false, false);
        let rendered = render_transcript(&state, &palette, &rich, 100, 35, &mut store);
        let text: String = rendered
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(text.contains('▀') && text.contains('█'));
        assert!(text.contains("axome"));
        assert!(text.contains("/repo/worktrees/cli-ergonomics/axome"));
        assert!(text.contains("feat/cli-ergonomics"));
        assert!(text.contains("4 changed"));
        assert!(text.contains("+120"));
        assert!(text.contains("-18"));
        assert!(text.contains("↑2"));
        assert!(text.contains("1 skill · 1 mode · memory bank"));
        assert!(text.contains("Continue"));
        assert!(text.contains("Main architecture"));
        assert!(text.contains("Polish CLI welcome"));
        assert!(!text.contains("Done thread"));
        assert!(!text.contains("Current Empty"));
        // Must not duplicate model/effort/shortcut-wall chrome.
        assert!(!text.contains("zebes/qwen4-35b"));
        assert!(!text.contains("Ctrl+T session tree"));

        // Preserves host order and wires clickable ResumeSession targets.
        let resumed: Vec<&str> = rendered
            .click_targets
            .iter()
            .filter_map(|t| match &t.action {
                TranscriptAction::ResumeSession(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(resumed, vec!["sess-recent", "sess-older"]);
    }

    #[test]
    fn coalesces_canonical_backend_switch_pair_without_mispairing_unseeded_change() {
        use crate::theme::ThemeMode;
        use axome_protocol::chat::ChatBackend;

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let mut state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.running = false;
        chat.entries = vec![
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
                    summary: "carried context summary".into(),
                    tokens_before: 4200,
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
        ];
        state.chat = Some(chat);

        let render_text = |state: &AppState| {
            let mut store = ImageStore::for_tests(false, false);
            render_transcript(state, &palette, &rich, 100, 35, &mut store)
                .lines
                .iter()
                .map(|l| {
                    l.spans
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        state.fold_level = FoldLevel::Folded;
        let folded = render_text(&state);
        assert_eq!(folded.matches("Switched to driven").count(), 1);
        assert_eq!(
            folded
                .matches("Switched to agy · seeded from history")
                .count(),
            1
        );
        assert!(!folded.contains("Switched provider"));
        assert!(!folded.contains("carried context summary"));

        state.fold_level = FoldLevel::OpenAll;
        let open = render_text(&state);
        assert_eq!(open.matches("Switched to driven").count(), 1);
        assert_eq!(
            open.matches("Switched to agy · seeded from history")
                .count(),
            1
        );
        assert!(!open.contains("Switched provider"));
        assert!(open.contains("carried context summary"));
    }
}
