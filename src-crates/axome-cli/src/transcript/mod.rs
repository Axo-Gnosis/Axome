//! Transcript projection: transforms [`ChatState`] into step-grouped,
//! syntax-highlighted Ratatui [`Line`]s using [`MarkdownRenderer`].

mod cards;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use axome_protocol::chat::{
    ChatBlock, ChatCompactionReason, ChatContent, ChatDeliverable, ChatEntry, ChatEntryBody,
    ChatFileChange, ChatMaintenance, ChatNestedCellState, ChatNotice, ChatPart, ChatRunOutcome,
    ChatSender, ChatState, ChatStepItem, ChatStepStatus, ChatStopReason, ChatToolRun,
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
    format_answer_footer, format_exit, render_artifact_card, render_ask_card, render_changes_card,
    render_review_card, tool_result_extra,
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

    // Index tool results and native `steps` entries by call_id so each tool call
    // row pairs cleanly with its output and `steps` transitions align in-place.
    let mut results = HashMap::new();
    let mut steps_by_call_id: HashMap<&str, &[ChatStepItem]> = HashMap::new();
    for entry in &chat.entries {
        match &entry.body {
            ChatEntryBody::ToolResult { call_id, .. } => {
                results.insert(call_id.as_str(), entry);
            }
            ChatEntryBody::Steps {
                call_id: Some(call_id),
                steps,
            } => {
                steps_by_call_id.insert(call_id.as_str(), steps.as_slice());
            }
            _ => {}
        }
    }

    let mut writer = Writer {
        state,
        chat,
        palette,
        rich,
        results,
        steps_by_call_id,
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
    steps_by_call_id: HashMap<&'a str, &'a [ChatStepItem]>,
    w: usize,
    max_img_rows: u16,
    images: &'a mut ImageStore,
    out: Vec<Line<'static>>,
    turn_anchors: Vec<TurnAnchor>,
    click_targets: Vec<ClickTarget>,
}

const STEPS_TOOL: &str = "steps";

fn tool_result_is_error(results: &HashMap<&str, &ChatEntry>, call_id: &str) -> bool {
    matches!(
        results.get(call_id).map(|entry| &entry.body),
        Some(ChatEntryBody::ToolResult { is_error: true, .. })
    )
}

fn is_hidden_steps_call(name: &str, call_id: &str, results: &HashMap<&str, &ChatEntry>) -> bool {
    name == STEPS_TOOL && !tool_result_is_error(results, call_id)
}

fn is_settled_step_status(status: ChatStepStatus) -> bool {
    matches!(
        status,
        ChatStepStatus::Done | ChatStepStatus::Skipped | ChatStepStatus::Failed
    )
}

fn collect_assistant_tool_call_ids<'a>(
    turn: &Turn<'a>,
    streaming: Option<&'a [ChatBlock]>,
) -> HashSet<&'a str> {
    let mut ids = HashSet::new();
    for entry in turn.items {
        if let ChatEntryBody::Assistant { blocks, .. } = &entry.body {
            for block in blocks {
                if let ChatBlock::ToolCall { id, .. } = block {
                    ids.insert(id.as_str());
                }
            }
        }
    }
    if let Some(blocks) = streaming {
        for block in blocks {
            if let ChatBlock::ToolCall { id, .. } = block {
                ids.insert(id.as_str());
            }
        }
    }
    ids
}

/// Cumulative step state for one turn under the speculative-only wiping invariant:
/// executed or settled (`Done`/`Skipped`/`Failed`) steps keep their recorded status even if later
/// snapshots omit them or send `[]`; only speculative (`Pending`) and unexecuted `InProgress`
/// steps come strictly from the latest snapshot.
#[derive(Default)]
struct TurnStepsState<'a> {
    saw_steps: bool,
    permanent: HashMap<&'a str, ChatStepStatus>,
    latest_snapshot: &'a [ChatStepItem],
    latest_map: HashMap<&'a str, ChatStepStatus>,
}

impl<'a> TurnStepsState<'a> {
    fn collect(
        turn: &Turn<'a>,
        steps_by_call_id: &HashMap<&'a str, &'a [ChatStepItem]>,
        results: &HashMap<&'a str, &'a ChatEntry>,
        assistant_tool_call_ids: &HashSet<&'a str>,
    ) -> Self {
        let mut state = Self::default();
        let mut active_titles: Vec<&'a str> = Vec::new();
        let apply =
            |state: &mut Self, active_titles: &mut Vec<&'a str>, snapshot: &'a [ChatStepItem]| {
                if !snapshot.is_empty() {
                    state.saw_steps = true;
                }
                state.latest_snapshot = snapshot;
                for item in snapshot {
                    let title = item.title.as_str();
                    if is_settled_step_status(item.status) || state.permanent.contains_key(title) {
                        state.permanent.insert(title, item.status);
                    }
                }
                active_titles.clear();
                for item in snapshot {
                    if item.status == ChatStepStatus::InProgress {
                        active_titles.push(item.title.as_str());
                    }
                }
            };

        for entry in turn.items {
            match &entry.body {
                ChatEntryBody::Assistant {
                    blocks,
                    stop_reason,
                    ..
                } => {
                    let in_tool_use = *stop_reason == ChatStopReason::ToolUse
                        || blocks.iter().any(|b| {
                            matches!(
                                b,
                                ChatBlock::ToolCall { id, name, .. }
                                    if !is_hidden_steps_call(name, id, results)
                            )
                        });
                    for block in blocks {
                        match block {
                            ChatBlock::ToolCall { id, name, .. } => {
                                if let Some(&snapshot) = steps_by_call_id.get(id.as_str()) {
                                    apply(&mut state, &mut active_titles, snapshot);
                                    continue;
                                }
                                if is_hidden_steps_call(name, id, results) {
                                    continue;
                                }
                                for &title in &active_titles {
                                    state
                                        .permanent
                                        .entry(title)
                                        .or_insert(ChatStepStatus::InProgress);
                                }
                            }
                            ChatBlock::Thinking { .. } => {
                                for &title in &active_titles {
                                    state
                                        .permanent
                                        .entry(title)
                                        .or_insert(ChatStepStatus::InProgress);
                                }
                            }
                            ChatBlock::Text { text } if in_tool_use && !text.trim().is_empty() => {
                                for &title in &active_titles {
                                    state
                                        .permanent
                                        .entry(title)
                                        .or_insert(ChatStepStatus::InProgress);
                                }
                            }
                            ChatBlock::Text { .. } => {}
                        }
                    }
                }
                ChatEntryBody::Steps { call_id, steps } => {
                    if call_id
                        .as_deref()
                        .is_none_or(|cid| !assistant_tool_call_ids.contains(cid))
                    {
                        apply(&mut state, &mut active_titles, steps);
                    }
                }
                ChatEntryBody::Notice {
                    notice: ChatNotice::JobWake { .. },
                } => {
                    for &title in &active_titles {
                        state
                            .permanent
                            .entry(title)
                            .or_insert(ChatStepStatus::InProgress);
                    }
                }
                _ => {}
            }
        }

        for item in state.latest_snapshot {
            state.latest_map.insert(item.title.as_str(), item.status);
        }
        for (title, status) in &mut state.permanent {
            if *status == ChatStepStatus::InProgress && !state.latest_map.contains_key(*title) {
                *status = ChatStepStatus::Done;
            }
        }
        state
    }

    fn resolve_title(&self, title: &str, fallback: ChatStepStatus) -> ChatStepStatus {
        self.latest_map
            .get(title)
            .or_else(|| self.permanent.get(title))
            .copied()
            .unwrap_or(fallback)
    }

    fn resolve_phase(&self, step_titles: &[&str], fallback: ChatStepStatus) -> ChatStepStatus {
        resolve_step_phase_status(step_titles, &self.latest_map, &self.permanent, fallback)
    }

    fn steps_done(&self) -> Option<(usize, usize)> {
        if !self.saw_steps {
            return None;
        }
        let mut done = 0usize;
        let mut total = 0usize;
        for &status in self.permanent.values() {
            total += 1;
            if status == ChatStepStatus::Done {
                done += 1;
            }
        }
        for item in self.latest_snapshot {
            if !self.permanent.contains_key(item.title.as_str()) {
                total += 1;
                if item.status == ChatStepStatus::Done {
                    done += 1;
                }
            }
        }
        (total > 0).then_some((done, total))
    }

    fn unstarted_items(&self) -> impl Iterator<Item = &'a ChatStepItem> {
        self.latest_snapshot.iter().filter(|item| {
            matches!(
                item.status,
                ChatStepStatus::Pending | ChatStepStatus::InProgress
            )
        })
    }
}

/// Phase-header state while expanding a finished turn's work.
#[derive(Default)]
struct FinishedStepRender<'a> {
    steps: TurnStepsState<'a>,
    rendered_phase_key: Option<String>,
    covered_step_titles: HashSet<&'a str>,
    assistant_tool_call_ids: HashSet<&'a str>,
    unstarted_flushed: bool,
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

impl<'a> Writer<'a> {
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
                let mut step_ctx = FinishedStepRender::default();
                self.assistant_blocks(streaming, false, 2, true, &mut None, &mut step_ctx);
            } else if !chat.live.tools.is_empty() {
                ensure_gap(&mut self.out);
                for tool in &chat.live.tools {
                    if tool.name == STEPS_TOOL {
                        continue;
                    }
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

        // Maintenance rule outside a turn (Compacting / Shaking / Switching backend).
        if let Some(maint) = chat.live.maintenance {
            ensure_gap(&mut self.out);
            let label = match maint {
                ChatMaintenance::Compact => "Compacting…",
                ChatMaintenance::Shake => "Shaking context…",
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

        // Pending artifact publish approval card directly in transcript.
        if let (Some(approval), Some(draft)) = (
            chat.live.artifact_approvals.first(),
            state.artifact_draft.as_ref(),
        ) {
            ensure_gap(&mut self.out);
            let start = self.out.len();
            render_artifact_card(
                approval,
                draft,
                state.focus == crate::state::Focus::ArtifactCard,
                palette,
                w,
                &mut self.out,
            );
            self.click_targets.push(ClickTarget {
                line_start: start,
                line_end: self.out.len(),
                action: TranscriptAction::FocusArtifact,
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
        turn: &Turn<'a>,
        is_latest: bool,
        prev_footer_key: &mut Option<FooterKey>,
    ) {
        let (state, chat, palette, w) = (self.state, self.chat, self.palette, self.w);
        let assistant_tool_call_ids = collect_assistant_tool_call_ids(turn, None);
        let step_state = TurnStepsState::collect(
            turn,
            &self.steps_by_call_id,
            &self.results,
            &assistant_tool_call_ids,
        );
        // Collect work steps & final assistant text across all assistant entries in this turn.
        let summary = summarize_turn(turn, &self.results, &step_state);
        let default_folded = match state.fold_level {
            FoldLevel::Folded => true,
            FoldLevel::OpenSteps | FoldLevel::OpenAll => false,
        };
        let work_folded = if state.toggled_turns.contains(&turn_idx) {
            !default_folded
        } else {
            default_folded
        };
        let has_work_header =
            summary.tool_calls > 0 || summary.thought_blocks > 0 || summary.steps_done.is_some();
        let work_indent = if has_work_header { 4 } else { 2 };

        // Summary header for finished work when there were tool calls, thoughts, or steps.
        if has_work_header {
            ensure_gap(&mut self.out);
            let line_idx = self.out.len();
            let caret = if work_folded { "▸" } else { "▾" };
            let dur = format_duration_ms(summary.duration_ms);
            let mut parts = vec![format!("{caret} Worked for {dur}")];
            if let Some((done, total)) = summary.steps_done {
                parts.push(format!("{done}/{total} steps"));
            } else if summary.steps > 0 {
                parts.push(format!(
                    "{} step{}",
                    summary.steps,
                    if summary.steps == 1 { "" } else { "s" }
                ));
            }
            if summary.tool_calls > 0 {
                parts.push(format!(
                    "{} tool call{}",
                    summary.tool_calls,
                    if summary.tool_calls == 1 { "" } else { "s" }
                ));
            }
            let label = parts.join(" · ");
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
        let mut step_ctx = FinishedStepRender {
            steps: step_state,
            rendered_phase_key: None,
            covered_step_titles: HashSet::new(),
            assistant_tool_call_ids,
            unstarted_flushed: false,
        };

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
                    let is_standalone_reply = *stop_reason != ChatStopReason::ToolUse
                        && !blocks.iter().any(|b| {
                            matches!(
                                b,
                                ChatBlock::ToolCall { id, name, .. }
                                    if !is_hidden_steps_call(name, id, &self.results)
                            )
                        });
                    self.assistant_blocks(
                        blocks,
                        work_folded,
                        work_indent,
                        is_final_assistant || is_standalone_reply,
                        &mut card,
                        &mut step_ctx,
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
                ChatEntryBody::ContextMoved { blocks } => {
                    self.flush_card(&mut card);
                    ensure_gap(&mut self.out);
                    self.out.push(
                        palette.labeled_rule(&format!("Moved {blocks} block(s) to out://"), w),
                    );
                }
                ChatEntryBody::Steps { call_id, steps } => {
                    if !work_folded
                        && call_id
                            .as_deref()
                            .is_none_or(|cid| !step_ctx.assistant_tool_call_ids.contains(cid))
                    {
                        self.render_finished_step_phase(steps, work_indent, &mut step_ctx);
                    }
                }
                ChatEntryBody::RunEnd { outcome, reason } => {
                    if !work_folded {
                        self.flush_finished_unstarted_steps(work_indent, &mut step_ctx);
                    }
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

        if !work_folded {
            self.flush_finished_unstarted_steps(work_indent, &mut step_ctx);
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
    let errored_steps: HashSet<&str> = entries
        .iter()
        .filter_map(|e| match &e.body {
            ChatEntryBody::ToolResult {
                call_id,
                tool_name,
                is_error: true,
                ..
            } if tool_name == STEPS_TOOL => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    let turns = group_turns(entries);
    turns
        .into_iter()
        .enumerate()
        .filter_map(|(idx, turn)| {
            let ids: Vec<String> = turn
                .items
                .iter()
                .filter(|item| match &item.body {
                    ChatEntryBody::Assistant { blocks, .. } => blocks.iter().any(|b| {
                        matches!(
                            b,
                            ChatBlock::ToolCall { id, name, .. }
                                if name != STEPS_TOOL || errored_steps.contains(id.as_str())
                        )
                    }),
                    ChatEntryBody::ToolResult {
                        tool_name,
                        is_error,
                        ..
                    } => tool_name != STEPS_TOOL || *is_error,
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
                        | ChatEntryBody::Steps { .. }
                        | ChatEntryBody::Notice { .. }
                        | ChatEntryBody::Compaction { .. }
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
    steps_done: Option<(usize, usize)>,
    tool_calls: usize,
    thought_blocks: usize,
}

fn summarize_turn(
    turn: &Turn<'_>,
    results: &HashMap<&str, &ChatEntry>,
    step_state: &TurnStepsState<'_>,
) -> TurnSummary {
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
                    ChatBlock::ToolCall { id, name, .. }
                        if is_hidden_steps_call(name, id, results) => {}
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
    let steps_done = step_state.steps_done();
    TurnSummary {
        duration_ms,
        steps,
        steps_done,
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

impl<'a> Writer<'a> {
    fn render_settled_step_row(&mut self, indent: usize, title: String, status: ChatStepStatus) {
        let glyph = step_status_glyph(status, true, self.palette);
        self.out.push(Line::from(vec![
            Span::raw(" ".repeat(indent)),
            glyph,
            Span::raw(" "),
            if matches!(status, ChatStepStatus::Skipped | ChatStepStatus::Pending) {
                self.palette.muted(title)
            } else {
                self.palette.dim(title)
            },
        ]));
    }

    fn flush_finished_unstarted_steps(&mut self, indent: usize, ctx: &mut FinishedStepRender<'a>) {
        if ctx.unstarted_flushed {
            return;
        }
        ctx.unstarted_flushed = true;
        let unstarted: Vec<(&'a str, ChatStepStatus)> = ctx
            .steps
            .unstarted_items()
            .filter(|item| !ctx.covered_step_titles.contains(item.title.as_str()))
            .map(|item| (item.title.as_str(), item.status))
            .collect();
        for (title, status) in unstarted {
            ctx.covered_step_titles.insert(title);
            self.render_settled_step_row(indent, title.to_owned(), status);
        }
    }

    /// Emits compact rows for zero-call settled steps and a phase header row
    /// inside expanded finished work when the active step phase changes.
    fn render_finished_step_phase(
        &mut self,
        snapshot: &'a [ChatStepItem],
        indent: usize,
        ctx: &mut FinishedStepRender<'a>,
    ) {
        for item in snapshot {
            if is_settled_step_status(item.status)
                && ctx.covered_step_titles.insert(item.title.as_str())
            {
                let status = ctx.steps.resolve_title(item.title.as_str(), item.status);
                self.render_settled_step_row(indent, item.title.clone(), status);
            }
        }
        let Some((key, title, step_titles, parallel)) = step_phase_from_snapshot(snapshot) else {
            return;
        };
        if ctx.rendered_phase_key.as_deref() == Some(key.as_str()) {
            return;
        }
        ctx.rendered_phase_key = Some(key);
        for &t in &step_titles {
            ctx.covered_step_titles.insert(t);
        }
        let status = ctx.steps.resolve_phase(&step_titles, ChatStepStatus::Done);
        let glyph = step_status_glyph(status, true, self.palette);
        let mut spans = vec![
            Span::raw(" ".repeat(indent)),
            glyph,
            Span::raw(" "),
            self.palette.dim(title),
        ];
        if parallel {
            spans.push(Span::raw(" "));
            spans.push(self.palette.muted("· parallel"));
        }
        self.out.push(Line::from(spans));
    }

    /// Renders one assistant message's blocks. Text after the last tool call of
    /// the final message is the answer, preceded by the turn's pending card.
    fn assistant_blocks(
        &mut self,
        blocks: &'a [ChatBlock],
        work_folded: bool,
        work_indent: usize,
        is_final_assistant: bool,
        card: &mut Option<PendingCard<'_>>,
        step_ctx: &mut FinishedStepRender<'a>,
    ) {
        let (palette, w) = (self.palette, self.w);
        let fold_level = self.state.fold_level;
        let answer_start = answer_start(blocks, &self.results);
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
                        if !work_folded {
                            self.flush_finished_unstarted_steps(work_indent, step_ctx);
                        }
                        self.flush_card(card);
                    }
                    ensure_gap(&mut self.out);
                    self.answer(trimmed);
                }
                ChatBlock::ToolCall {
                    id,
                    name,
                    arguments,
                    partial,
                } => {
                    if let Some(&snapshot) = self.steps_by_call_id.get(id.as_str()) {
                        if !work_folded {
                            self.render_finished_step_phase(snapshot, work_indent, step_ctx);
                        }
                        continue;
                    }
                    if is_hidden_steps_call(name, id, &self.results) {
                        continue;
                    }
                    self.tool_call(id, name, arguments, *partial, work_indent, work_folded);
                }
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
/// visible (non-hidden-`steps`) tool call (all blocks when there is none).
fn answer_start(blocks: &[ChatBlock], results: &HashMap<&str, &ChatEntry>) -> usize {
    blocks
        .iter()
        .rposition(|b| {
            matches!(
                b,
                ChatBlock::ToolCall { id, name, .. } if !is_hidden_steps_call(name, id, results)
            )
        })
        .map_or(0, |idx| idx + 1)
}

/// Extracts all non-empty assistant text blocks in the message.
fn assistant_final_text(blocks: &[ChatBlock]) -> String {
    let parts: Vec<&str> = blocks
        .iter()
        .filter_map(|block| match block {
            ChatBlock::Text { text } => Some(text.trim()).filter(|t| !t.is_empty()),
            _ => None,
        })
        .collect();
    parts.join("\n\n")
}

/// The latest nonempty assistant text among `entries`, scanning backwards so
/// a newest message without text falls back to older ones.
pub fn last_reply(entries: &[ChatEntry]) -> Option<String> {
    entries.iter().rev().find_map(|entry| {
        let ChatEntryBody::Assistant { blocks, .. } = &entry.body else {
            return None;
        };
        let reply = assistant_final_text(blocks);
        (!reply.is_empty()).then_some(reply)
    })
}

/// Returns copyable text for the turn anchored at `user_entry_id`: prefers
/// `last_reply` (all non-empty text blocks from the latest assistant message
/// containing text), falling back to the user prompt text.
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
    phase_key: Option<String>,
    title: String,
    step_titles: Vec<&'a str>,
    fallback_status: ChatStepStatus,
    parallel: bool,
    call_count: usize,
    items: Vec<LiveStepItem<'a>>,
}

/// Extracts `(phase_key, display_title, individual_titles, parallel)` from the
/// active `InProgress` entries of a structured `Steps` snapshot.
fn step_phase_from_snapshot<'a>(
    snapshot: &'a [ChatStepItem],
) -> Option<(String, String, Vec<&'a str>, bool)> {
    let actives: Vec<&'a str> = snapshot
        .iter()
        .filter(|s| s.status == ChatStepStatus::InProgress)
        .map(|s| s.title.as_str())
        .collect();
    if actives.is_empty() {
        return None;
    }
    if actives.len() == 1 {
        let title = actives[0];
        Some((
            format!("step:{title}"),
            title.to_owned(),
            vec![title],
            false,
        ))
    } else {
        let joined = actives.join(" + ");
        Some((format!("parallel:{joined}"), joined, actives, true))
    }
}

/// Resolves a phase's status from the latest snapshot and permanent executed/settled status map
/// without allocating intermediate status vectors.
fn resolve_step_phase_status(
    step_titles: &[&str],
    latest_map: &HashMap<&str, ChatStepStatus>,
    permanent: &HashMap<&str, ChatStepStatus>,
    fallback: ChatStepStatus,
) -> ChatStepStatus {
    if step_titles.is_empty() {
        return fallback;
    }
    let mut any_in_progress = false;
    let mut any_failed = false;
    let mut all_skipped = true;
    for &title in step_titles {
        let status = latest_map
            .get(title)
            .or_else(|| permanent.get(title))
            .copied()
            .unwrap_or(fallback);
        if status == ChatStepStatus::InProgress {
            any_in_progress = true;
        }
        if status == ChatStepStatus::Failed {
            any_failed = true;
        }
        if status != ChatStepStatus::Skipped {
            all_skipped = false;
        }
    }
    if any_in_progress {
        ChatStepStatus::InProgress
    } else if any_failed {
        ChatStepStatus::Failed
    } else if all_skipped {
        ChatStepStatus::Skipped
    } else {
        ChatStepStatus::Done
    }
}

fn step_status_glyph(status: ChatStepStatus, settled: bool, palette: &Palette) -> Span<'static> {
    match status {
        ChatStepStatus::Done => palette.ok("✓"),
        ChatStepStatus::Failed => palette.err("✗"),
        ChatStepStatus::Skipped => palette.muted("⊘"),
        ChatStepStatus::Pending => palette.muted("○"),
        ChatStepStatus::InProgress if settled => palette.muted("⏸"),
        ChatStepStatus::InProgress => palette.accent("●"),
    }
}

enum LiveTimeline<'a> {
    Step(LiveStep<'a>),
    Prose(&'a str),
}

struct LiveTurnAcc<'a> {
    active_phase: Option<(String, String, Vec<&'a str>, bool)>,
    saw_steps: bool,
    covered_step_titles: HashSet<&'a str>,
    permanent: HashMap<&'a str, ChatStepStatus>,
    latest_snapshot: &'a [ChatStepItem],
    assistant_tool_call_ids: HashSet<&'a str>,
    seen_tool_ids: HashSet<&'a str>,
    timeline: Vec<LiveTimeline<'a>>,
}

impl<'a> LiveTurnAcc<'a> {
    fn new(assistant_tool_call_ids: HashSet<&'a str>) -> Self {
        Self {
            active_phase: None,
            saw_steps: false,
            covered_step_titles: HashSet::new(),
            permanent: HashMap::new(),
            latest_snapshot: &[],
            assistant_tool_call_ids,
            seen_tool_ids: HashSet::new(),
            timeline: Vec::new(),
        }
    }

    fn apply_snapshot(&mut self, snapshot: &'a [ChatStepItem]) {
        if !snapshot.is_empty() {
            self.saw_steps = true;
        }
        self.latest_snapshot = snapshot;
        for item in snapshot {
            let title = item.title.as_str();
            if is_settled_step_status(item.status) || self.permanent.contains_key(title) {
                self.permanent.insert(title, item.status);
            }
            if is_settled_step_status(item.status) && self.covered_step_titles.insert(title) {
                self.timeline.push(LiveTimeline::Step(LiveStep {
                    phase_key: Some(format!("settled:{title}")),
                    title: title.to_owned(),
                    step_titles: vec![title],
                    fallback_status: item.status,
                    parallel: false,
                    call_count: 0,
                    items: Vec::new(),
                }));
            }
        }
        self.active_phase = step_phase_from_snapshot(snapshot);
    }

    fn ensure_phase(&mut self, post_plan_fallback: &str) -> &mut LiveStep<'a> {
        let target_key = self.active_phase.as_ref().map(|(k, ..)| k.as_str());
        let matches_last = matches!(
            self.timeline.last(),
            Some(LiveTimeline::Step(s)) if s.phase_key.as_deref() == target_key
        );
        if !matches_last {
            let (phase_key, title, step_titles, parallel) = match &self.active_phase {
                Some((k, t, titles, par)) => {
                    for &title in titles {
                        self.covered_step_titles.insert(title);
                        self.permanent
                            .entry(title)
                            .or_insert(ChatStepStatus::InProgress);
                    }
                    (Some(k.clone()), t.clone(), titles.clone(), *par)
                }
                None => (
                    None,
                    if self.saw_steps {
                        post_plan_fallback.to_owned()
                    } else {
                        "Exploring".to_owned()
                    },
                    Vec::new(),
                    false,
                ),
            };
            self.timeline.push(LiveTimeline::Step(LiveStep {
                phase_key,
                title,
                step_titles,
                fallback_status: ChatStepStatus::Done,
                parallel,
                call_count: 0,
                items: Vec::new(),
            }));
        }
        match self.timeline.last_mut() {
            Some(LiveTimeline::Step(step)) => step,
            _ => unreachable!("just matched or pushed LiveTimeline::Step"),
        }
    }
}

fn push_live_blocks<'a>(
    blocks: &'a [ChatBlock],
    steps_by_call_id: &HashMap<&'a str, &'a [ChatStepItem]>,
    results: &HashMap<&'a str, &'a ChatEntry>,
    acc: &mut LiveTurnAcc<'a>,
) {
    for block in blocks {
        match block {
            ChatBlock::Text { text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                acc.timeline.push(LiveTimeline::Prose(trimmed));
            }
            ChatBlock::Thinking { text, redacted } => {
                acc.ensure_phase("Thinking")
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
                acc.seen_tool_ids.insert(id.as_str());
                if let Some(&snapshot) = steps_by_call_id.get(id.as_str()) {
                    acc.apply_snapshot(snapshot);
                    continue;
                }
                if is_hidden_steps_call(name, id, results) {
                    continue;
                }
                let step = acc.ensure_phase("Work");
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
    /// Renders an in-progress turn with structured `Entry::Steps` phase folding
    /// (earlier phases collapse to `▸ ✓ title · N calls`, active phase stays
    /// open, upcoming `pending` rows render dimmed below) and a rolling output
    /// tail on actively running tools.
    fn live_turn<'a>(&mut self, turn_idx: usize, turn: &Turn<'a>) {
        let (state, chat, palette, w) = (self.state, self.chat, self.palette, self.w);
        let assistant_tool_call_ids =
            collect_assistant_tool_call_ids(turn, chat.streaming.as_deref());
        let mut acc = LiveTurnAcc::new(assistant_tool_call_ids);
        let mut standalone_notices: Vec<&ChatNotice> = Vec::new();
        let title_max = w.saturating_sub(24).max(20);

        for entry in turn.items {
            match &entry.body {
                ChatEntryBody::Assistant { blocks, .. } => {
                    push_live_blocks(blocks, &self.steps_by_call_id, &self.results, &mut acc);
                }
                ChatEntryBody::Steps { call_id, steps } => {
                    if call_id
                        .as_deref()
                        .is_none_or(|cid| !acc.assistant_tool_call_ids.contains(cid))
                    {
                        acc.apply_snapshot(steps);
                    }
                }
                ChatEntryBody::Notice { notice } => {
                    if matches!(notice, ChatNotice::JobWake { .. }) {
                        acc.ensure_phase("Background update")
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
            push_live_blocks(streaming, &self.steps_by_call_id, &self.results, &mut acc);
        }

        // Include any live tools whose call_id hasn't appeared in blocks yet.
        for tool in &chat.live.tools {
            if tool.name == STEPS_TOOL || acc.seen_tool_ids.contains(tool.call_id.as_str()) {
                continue;
            }
            let step = acc.ensure_phase("Work");
            step.call_count += 1;
            step.items.push(LiveStepItem::RunningTool(tool));
        }

        let latest_map: HashMap<&str, ChatStepStatus> = acc
            .latest_snapshot
            .iter()
            .map(|item| (item.title.as_str(), item.status))
            .collect();
        for (title, status) in &mut acc.permanent {
            if *status == ChatStepStatus::InProgress && !latest_map.contains_key(*title) {
                *status = ChatStepStatus::Done;
            }
        }

        let last_step_idx = acc
            .timeline
            .iter()
            .rposition(|item| matches!(item, LiveTimeline::Step(_)));

        let mut idx = 0;
        let mut step_idx = 0usize;
        let mut prev_was_step = false;
        while idx < acc.timeline.len() {
            match &acc.timeline[idx] {
                LiveTimeline::Prose(_) => {
                    let start = idx;
                    let mut parts = Vec::new();
                    while idx < acc.timeline.len() {
                        let LiveTimeline::Prose(text) = acc.timeline[idx] else {
                            break;
                        };
                        parts.push(text);
                        idx += 1;
                    }
                    ensure_gap(&mut self.out);
                    prev_was_step = false;
                    if start + 1 == idx {
                        self.answer(parts[0]);
                    } else {
                        self.answer(&parts.join("\n\n"));
                    }
                }
                LiveTimeline::Step(step) => {
                    let this_step_idx = step_idx;
                    step_idx += 1;
                    let is_active = Some(idx) == last_step_idx;
                    idx += 1;
                    if !prev_was_step {
                        ensure_gap(&mut self.out);
                    }
                    prev_was_step = true;

                    let display_title = first_line_preview(&step.title, title_max);
                    if step.items.is_empty() && !step.step_titles.is_empty() {
                        let status = resolve_step_phase_status(
                            &step.step_titles,
                            &latest_map,
                            &acc.permanent,
                            step.fallback_status,
                        );
                        self.render_settled_step_row(2, display_title, status);
                        continue;
                    }
                    let default_folded = !is_active && state.fold_level == FoldLevel::Folded;
                    let folded = if state.toggled_steps.contains(&(turn_idx, this_step_idx)) {
                        !default_folded
                    } else {
                        default_folded
                    };
                    let hdr_line = self.out.len();
                    let status_glyph = (!step.step_titles.is_empty()).then(|| {
                        let status = resolve_step_phase_status(
                            &step.step_titles,
                            &latest_map,
                            &acc.permanent,
                            step.fallback_status,
                        );
                        // While a turn is running, earlier chunks of a still-active step never show
                        // the settled pause glyph.
                        let display_status = if !is_active && status == ChatStepStatus::InProgress {
                            ChatStepStatus::Done
                        } else {
                            status
                        };
                        step_status_glyph(display_status, false, palette)
                    });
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
                        let mut spans = vec![Span::raw("  "), palette.dim("▸ ")];
                        if let Some(glyph) = status_glyph {
                            spans.push(glyph);
                            spans.push(Span::raw(" "));
                        }
                        spans.push(palette.dim(format!("{display_title}{calls}")));
                        self.out.push(Line::from(spans));
                    } else {
                        let mut spans =
                            vec![Span::raw("  "), palette.accent_soft("▾"), Span::raw(" ")];
                        if let Some(glyph) = status_glyph {
                            spans.push(glyph);
                            spans.push(Span::raw(" "));
                        }
                        spans.push(if is_active {
                            Span::raw(display_title)
                        } else {
                            palette.dim(display_title)
                        });
                        if step.parallel {
                            spans.push(Span::raw(" "));
                            spans.push(palette.muted("· parallel"));
                        }
                        self.out.push(Line::from(spans));
                    }
                    self.click_targets.push(ClickTarget {
                        line_start: hdr_line,
                        line_end: self.out.len(),
                        action: TranscriptAction::ToggleStep(turn_idx, this_step_idx),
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
        }

        // Upcoming structured steps (active steps with no tools yet + pending rows).
        if !acc.latest_snapshot.is_empty() {
            let last_step = last_step_idx.and_then(|i| match &acc.timeline[i] {
                LiveTimeline::Step(s) => Some(s),
                LiveTimeline::Prose(_) => None,
            });
            let last_matches_active = last_step.is_some_and(|s| {
                s.phase_key.is_some()
                    && s.phase_key.as_deref() == acc.active_phase.as_ref().map(|(k, ..)| k.as_str())
            });
            let covered_active: HashSet<&str> = if last_matches_active {
                last_step
                    .map(|s| s.step_titles.iter().copied().collect())
                    .unwrap_or_default()
            } else {
                HashSet::new()
            };
            let pending_active: Vec<&ChatStepItem> = acc
                .latest_snapshot
                .iter()
                .filter(|s| {
                    s.status == ChatStepStatus::InProgress
                        && !covered_active.contains(s.title.as_str())
                })
                .collect();
            let upcoming: Vec<&ChatStepItem> = acc
                .latest_snapshot
                .iter()
                .filter(|s| s.status == ChatStepStatus::Pending)
                .collect();
            if !pending_active.is_empty() || !upcoming.is_empty() {
                if !prev_was_step {
                    ensure_gap(&mut self.out);
                }
                for item in pending_active {
                    self.out.push(Line::from(vec![
                        Span::raw("  "),
                        step_status_glyph(ChatStepStatus::InProgress, false, palette),
                        Span::raw(" "),
                        Span::raw(first_line_preview(&item.title, title_max)),
                    ]));
                }
                for item in upcoming {
                    self.out.push(Line::from(vec![
                        Span::raw("  "),
                        step_status_glyph(ChatStepStatus::Pending, false, palette),
                        Span::raw(" "),
                        palette.muted(first_line_preview(&item.title, title_max)),
                    ]));
                }
            }
        }

        for notice in standalone_notices {
            ensure_gap(&mut self.out);
            render_notice(notice, palette, w, 2, &mut self.out);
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
    fn live_turn_folds_prior_steps_renders_pending_rows_and_tails_active_tool_output() {
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{ChatServiceTier, ChatThinking, ChatUsage};

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let mut state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.running = true;
        let zero_usage = || ChatUsage {
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            total_tokens: 0,
            cost: None,
            cost_billed: false,
        };
        chat.entries = vec![
            user_entry("u1", "run checks", None),
            // Native parallel [steps, read] assistant message: `steps` aligns in-place and hides its raw row.
            ChatEntry {
                id: "a1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks: vec![
                        ChatBlock::ToolCall {
                            id: "step-1".into(),
                            name: "steps".into(),
                            arguments: serde_json::json!({}),
                            partial: false,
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
                    usage: zero_usage(),
                    failure: None,
                },
            },
            ChatEntry {
                id: "s1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Steps {
                    call_id: Some("step-1".into()),
                    steps: vec![
                        ChatStepItem {
                            title: "Inspect Cargo.toml".into(),
                            status: ChatStepStatus::InProgress,
                        },
                        ChatStepItem {
                            title: "Run test suite".into(),
                            status: ChatStepStatus::Pending,
                        },
                        ChatStepItem {
                            title: "Summarize results".into(),
                            status: ChatStepStatus::Pending,
                        },
                    ],
                },
            },
            // Out-of-band (ACP-style, call_id: None) transition to phase 2.
            ChatEntry {
                id: "s2".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Steps {
                    call_id: None,
                    steps: vec![
                        ChatStepItem {
                            title: "Inspect Cargo.toml".into(),
                            status: ChatStepStatus::Done,
                        },
                        ChatStepItem {
                            title: "Run test suite".into(),
                            status: ChatStepStatus::InProgress,
                        },
                        ChatStepItem {
                            title: "Summarize results".into(),
                            status: ChatStepStatus::Pending,
                        },
                    ],
                },
            },
        ];
        chat.streaming = Some(vec![ChatBlock::ToolCall {
            id: "c2".into(),
            name: "bash".into(),
            arguments: serde_json::json!({ "command": "cargo test" }),
            partial: false,
        }]);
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

        // Step 0 folded with its resolved done check and 1 call (excluding raw `steps` tool).
        assert!(
            texts
                .iter()
                .any(|t| t.contains("▸ ✓ Inspect Cargo.toml · 1 call")),
            "expected folded step 0 in {texts:#?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("▾ ● Run test suite")),
            "expected active step 1 in {texts:#?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("○ Summarize results")),
            "expected pending row in {texts:#?}"
        );
        assert!(!texts.iter().any(|t| t.contains("steps")));
        assert!(!texts.iter().any(|t| t.contains("line 2")));
        assert!(texts.iter().any(|t| t.contains("│ line 3")));
        assert!(texts.iter().any(|t| t.contains("│ line 7")));

        // Settled turn renders unclosed InProgress statically (⏸) and reports done/total steps.
        let settled_chat = state.chat.as_mut().unwrap();
        settled_chat.live.running = false;
        settled_chat.streaming = None;
        settled_chat.live.tools.clear();
        state.fold_level = FoldLevel::OpenSteps;
        let settled = render_transcript(&state, &palette, &rich, 100, 40, &mut images);
        let settled_texts: Vec<String> = settled
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(
            settled_texts
                .iter()
                .any(|t| t.contains("1/3 steps · 1 tool call")),
            "expected 1/3 steps header in {settled_texts:#?}"
        );
        assert!(
            settled_texts.iter().any(|t| t.contains("⏸ Run test suite")),
            "expected static pause glyph for unclosed settled step in {settled_texts:#?}"
        );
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

    #[test]
    fn steps_parity_covers_pre_assistant_order_errors_replan_unstarted_parallel_and_reply() {
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{ChatContent, ChatServiceTier, ChatUsage};

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let render_text = |state: &AppState| {
            let mut store = ImageStore::for_tests(false, false);
            render_transcript(state, &palette, &rich, 100, 40, &mut store)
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
        let step_item = |title: &str, status: ChatStepStatus| ChatStepItem {
            title: title.into(),
            status,
        };
        let user_entry = ChatEntry {
            id: "u1".into(),
            timestamp: String::new(),
            body: ChatEntryBody::User {
                parts: vec![ChatPart::Text { text: "go".into() }],
                anchor: None,
                siblings: Vec::new(),
                from: None,
                keywords: Vec::new(),
                request_id: None,
            },
        };
        let mk_assistant =
            |id: &str, blocks: Vec<ChatBlock>, stop_reason: ChatStopReason| ChatEntry {
                id: id.into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks,
                    model: "test/m".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: None,
                    stop_reason,
                    error: None,
                    usage: ChatUsage {
                        input: 0,
                        output: 0,
                        cache_read: 0,
                        cache_write: 0,
                        total_tokens: 0,
                        cost: None,
                        cost_billed: false,
                    },
                    duration_ms: Some(10),
                    setup: None,
                    failure: None,
                },
            };

        // 1. Pre-Assistant Entry::Steps (ACP+MCP order), failed `steps` call, re-plan dropping a
        //    skipped step + empty snapshot preserving history, unstarted pending row in finished turn,
        //    and final reply emitted alongside a hidden `steps` call.
        let mut state = AppState::new("/repo/test".into());
        state.fold_level = FoldLevel::OpenAll;
        let mut chat = crate::state::test_chat();
        chat.live.running = false;
        chat.entries = vec![
            user_entry.clone(),
            // Entry::Steps arrives BEFORE Assistant (ACP+MCP order) -> must not duplicate.
            ChatEntry {
                id: "s1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Steps {
                    call_id: Some("tc_s1".into()),
                    steps: vec![
                        step_item("Inspect files", ChatStepStatus::InProgress),
                        step_item("Optional lint", ChatStepStatus::Skipped),
                        step_item("Speculative step", ChatStepStatus::Pending),
                    ],
                },
            },
            mk_assistant(
                "a1",
                vec![
                    ChatBlock::ToolCall {
                        id: "tc_s1".into(),
                        name: "steps".into(),
                        arguments: serde_json::json!({}),
                        partial: false,
                    },
                    ChatBlock::ToolCall {
                        id: "tc_read".into(),
                        name: "read".into(),
                        arguments: serde_json::json!({ "path": "a.rs" }),
                        partial: false,
                    },
                    ChatBlock::ToolCall {
                        id: "tc_s_bad".into(),
                        name: "steps".into(),
                        arguments: serde_json::json!({ "steps": [] }),
                        partial: false,
                    },
                ],
                ChatStopReason::ToolUse,
            ),
            ChatEntry {
                id: "tr_bad".into(),
                timestamp: String::new(),
                body: ChatEntryBody::ToolResult {
                    call_id: "tc_s_bad".into(),
                    tool_name: "steps".into(),
                    content: vec![ChatContent::Text {
                        text: "steps must contain at least one item".into(),
                    }],
                    details: None,
                    is_error: true,
                    deliverables: Vec::new(),
                    duration_ms: Some(1),
                },
            },
            // Re-plan omits "Optional lint" (was Skipped) and replaces speculative step with "Final check" (Pending).
            ChatEntry {
                id: "s2".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Steps {
                    call_id: Some("tc_s2".into()),
                    steps: vec![
                        step_item("Inspect files", ChatStepStatus::Failed),
                        step_item("Final check", ChatStepStatus::Pending),
                    ],
                },
            },
            mk_assistant(
                "a2",
                vec![
                    ChatBlock::Text {
                        text: "All done here.".into(),
                    },
                    ChatBlock::ToolCall {
                        id: "tc_s2".into(),
                        name: "steps".into(),
                        arguments: serde_json::json!({}),
                        partial: false,
                    },
                ],
                ChatStopReason::Stop,
            ),
        ];
        // Verify last_reply sees final text before hidden `steps` call.
        assert_eq!(last_reply(&chat.entries).as_deref(), Some("All done here."));

        state.chat = Some(chat);
        let rendered = render_text(&state);
        // Header counts permanent ("Inspect files" Failed, "Optional lint" Skipped) + remaining ("Final check" Pending) = 0/3 steps.
        assert!(rendered.contains("0/3 steps"), "rendered:\n{rendered}");
        // Pre-Assistant Entry::Steps was not duplicated.
        assert_eq!(
            rendered.matches("Inspect files").count(),
            1,
            "rendered:\n{rendered}"
        );
        assert!(
            rendered.contains("✗ Inspect files"),
            "rendered:\n{rendered}"
        );
        // Re-plan preserved Skipped status instead of rewriting to ✓ Done.
        assert!(
            rendered.contains("⊘ Optional lint"),
            "rendered:\n{rendered}"
        );
        // Unstarted Pending row renders in expanded finished turn; wiped speculative step does not.
        assert!(rendered.contains("○ Final check"), "rendered:\n{rendered}");
        assert!(
            !rendered.contains("Speculative step"),
            "rendered:\n{rendered}"
        );
        // Failed `steps` tool call is visible.
        assert!(
            rendered.contains("steps must contain at least one item"),
            "rendered:\n{rendered}"
        );
        assert!(rendered.contains("All done here."), "rendered:\n{rendered}");

        // 2. Live turn: transitioning from parallel ("A + B") to solo ("B" InProgress) shows solo "● B".
        let mut live_state = AppState::new("/repo/test".into());
        let mut live_chat = crate::state::test_chat();
        live_chat.live.running = true;
        live_chat.entries = vec![
            user_entry,
            ChatEntry {
                id: "ls1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Steps {
                    call_id: None,
                    steps: vec![
                        step_item("Step A", ChatStepStatus::InProgress),
                        step_item("Step B", ChatStepStatus::InProgress),
                    ],
                },
            },
            mk_assistant(
                "la1",
                vec![ChatBlock::ToolCall {
                    id: "tc_p".into(),
                    name: "read".into(),
                    arguments: serde_json::json!({ "path": "a.rs" }),
                    partial: false,
                }],
                ChatStopReason::ToolUse,
            ),
            ChatEntry {
                id: "ls2".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Steps {
                    call_id: None,
                    steps: vec![
                        step_item("Step A", ChatStepStatus::Done),
                        step_item("Step B", ChatStepStatus::InProgress),
                    ],
                },
            },
        ];
        live_state.chat = Some(live_chat);
        let live_rendered = render_text(&live_state);
        assert!(
            live_rendered.contains("● Step B"),
            "expected solo active Step B after parallel phase:\n{live_rendered}"
        );
    }

    #[test]
    fn prose_before_ask_or_yield_renders_when_folded_and_joins_reply() {
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{
            ChatBlob, ChatChanges, ChatFileChange, ChatServiceTier, ChatUsage,
        };
        use axome_protocol::file_diff::GitStatus;
        use std::collections::BTreeMap;

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let render_text = |state: &AppState| {
            let mut store = ImageStore::for_tests(false, false);
            render_transcript(state, &palette, &rich, 100, 40, &mut store)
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
        let empty_usage = || ChatUsage {
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            total_tokens: 0,
            cost: None,
            cost_billed: false,
        };
        let user_entry = ChatEntry {
            id: "u1".into(),
            timestamp: String::new(),
            body: ChatEntryBody::User {
                parts: vec![ChatPart::Text { text: "go".into() }],
                anchor: None,
                siblings: Vec::new(),
                from: None,
                keywords: Vec::new(),
                request_id: None,
            },
        };
        let mk_assistant =
            |id: &str, blocks: Vec<ChatBlock>, stop_reason: ChatStopReason| ChatEntry {
                id: id.into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks,
                    model: "test/m".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: None,
                    stop_reason,
                    error: None,
                    usage: empty_usage(),
                    duration_ms: Some(10),
                    setup: None,
                    failure: None,
                },
            };

        let ask_blocks = vec![
            ChatBlock::Thinking {
                text: "weighing".into(),
                redacted: false,
            },
            ChatBlock::Text {
                text: "Pick an option.".into(),
            },
            ChatBlock::ToolCall {
                id: "tc_ask".into(),
                name: "ask".into(),
                arguments: serde_json::json!({ "prompt": "Which?" }),
                partial: false,
            },
        ];
        let yield_blocks = vec![
            ChatBlock::Text {
                text: "Handing off now.".into(),
            },
            ChatBlock::ToolCall {
                id: "tc_yield".into(),
                name: "yield".into(),
                arguments: serde_json::json!({}),
                partial: false,
            },
        ];

        // Finished turn (default folded): interleaved prose renders while the changes card waits
        // until the final answer.
        let mut state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.running = false;
        chat.entries = vec![
            user_entry.clone(),
            mk_assistant("a1", ask_blocks.clone(), ChatStopReason::ToolUse),
            ChatEntry {
                id: "tr_ask".into(),
                timestamp: String::new(),
                body: ChatEntryBody::ToolResult {
                    call_id: "tc_ask".into(),
                    tool_name: "ask".into(),
                    content: Vec::new(),
                    details: None,
                    is_error: false,
                    deliverables: Vec::new(),
                    duration_ms: Some(1),
                },
            },
            mk_assistant("a2", yield_blocks.clone(), ChatStopReason::ToolUse),
            mk_assistant(
                "a3",
                vec![ChatBlock::Text {
                    text: "Final summary.".into(),
                }],
                ChatStopReason::Stop,
            ),
            ChatEntry {
                id: "end1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::RunEnd {
                    outcome: axome_protocol::chat::ChatRunOutcome::Done,
                    reason: None,
                },
            },
        ];
        let mut groups = BTreeMap::new();
        groups.insert(
            "turn-0".into(),
            vec![ChatFileChange {
                path: "/repo/test/a.rs".into(),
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
                additions: Some(1),
                deletions: Some(0),
                observed: false,
                unfinished: false,
            }],
        );
        state.changes = Some(ChatChanges {
            session: Vec::new(),
            groups,
        });

        let rendered = {
            state.chat = Some(chat.clone());
            render_text(&state)
        };
        let pos_ask = rendered
            .find("Pick an option.")
            .expect("prose before ask must render when folded");
        let pos_yield = rendered
            .find("Handing off now.")
            .expect("prose before yield must render when folded");
        let pos_card = rendered
            .find("1 file changed")
            .expect("changes card should render before final answer");
        let pos_final = rendered
            .find("Final summary.")
            .expect("final answer must render");
        assert!(
            pos_ask < pos_yield && pos_yield < pos_card && pos_card < pos_final,
            "rendered:\n{rendered}"
        );

        // last_reply and turn_copy_text include prose accompanying ask/yield.
        let ask_only = vec![
            user_entry.clone(),
            mk_assistant("a_ask", ask_blocks, ChatStopReason::ToolUse),
        ];
        assert_eq!(last_reply(&ask_only).as_deref(), Some("Pick an option."));
        assert_eq!(
            turn_copy_text(&ask_only, "u1"),
            Some(("turn reply", "Pick an option.".into()))
        );
        let yield_only = vec![
            user_entry.clone(),
            mk_assistant("a_yield", yield_blocks, ChatStopReason::ToolUse),
        ];
        assert_eq!(last_reply(&yield_only).as_deref(), Some("Handing off now."));
        assert_eq!(
            turn_copy_text(&yield_only, "u1"),
            Some(("turn reply", "Handing off now.".into()))
        );

        // Live turn: prose before a tool call renders even when the Work phase is folded.
        let mut live_state = AppState::new("/repo/test".into());
        let mut live_chat = crate::state::test_chat();
        live_chat.live.running = true;
        live_chat.entries = vec![
            user_entry,
            mk_assistant(
                "la1",
                vec![
                    ChatBlock::Text {
                        text: "Checking status.".into(),
                    },
                    ChatBlock::ToolCall {
                        id: "tc_r".into(),
                        name: "read".into(),
                        arguments: serde_json::json!({ "path": "a.rs" }),
                        partial: false,
                    },
                ],
                ChatStopReason::ToolUse,
            ),
        ];
        live_state.toggled_steps.insert((0, 0));
        live_state.chat = Some(live_chat);
        let live_rendered = render_text(&live_state);
        assert!(
            live_rendered.contains("Checking status."),
            "live prose should stay visible when Work is folded:\n{live_rendered}"
        );
    }

    #[test]
    fn live_turn_renders_interleaved_prose_in_chronological_order() {
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{ChatServiceTier, ChatUsage};
        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let render_text = |state: &AppState| {
            let mut store = ImageStore::for_tests(false, false);
            render_transcript(state, &palette, &rich, 100, 40, &mut store)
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
        let entries = vec![
            ChatEntry {
                id: "u1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::User {
                    parts: vec![ChatPart::Text {
                        text: "Run two checks".into(),
                    }],
                    anchor: None,
                    siblings: Vec::new(),
                    from: None,
                    keywords: Vec::new(),
                    request_id: None,
                },
            },
            ChatEntry {
                id: "a1".into(),
                timestamp: String::new(),
                body: ChatEntryBody::Assistant {
                    blocks: vec![
                        ChatBlock::Text {
                            text: "First note.".into(),
                        },
                        ChatBlock::ToolCall {
                            id: "tc1".into(),
                            name: "read".into(),
                            arguments: serde_json::json!({ "path": "first.rs" }),
                            partial: false,
                        },
                        ChatBlock::Text {
                            text: "Middle note.".into(),
                        },
                        ChatBlock::ToolCall {
                            id: "tc2".into(),
                            name: "read".into(),
                            arguments: serde_json::json!({ "path": "second.rs" }),
                            partial: false,
                        },
                        ChatBlock::Text {
                            text: "Closing note.".into(),
                        },
                    ],
                    model: "test/m".into(),
                    service_tier: ChatServiceTier::Standard,
                    thinking: None,
                    stop_reason: ChatStopReason::ToolUse,
                    error: None,
                    usage: ChatUsage {
                        input: 0,
                        output: 0,
                        cache_read: 0,
                        cache_write: 0,
                        total_tokens: 0,
                        cost: None,
                        cost_billed: false,
                    },
                    duration_ms: Some(10),
                    setup: None,
                    failure: None,
                },
            },
        ];

        // Default Folded: earlier phase collapses, last phase stays open even after Closing note.
        let mut folded_state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.running = true;
        chat.entries = entries;
        folded_state.chat = Some(chat.clone());
        let folded = render_text(&folded_state);
        let p_t1 = folded.find("First note.").expect("text1 missing");
        let p_tool1 = folded
            .find("▸ Exploring · 1 call")
            .expect("earlier tool phase should fold");
        let p_t2 = folded.find("Middle note.").expect("text2 missing");
        let p_tool2 = folded
            .find("second.rs")
            .expect("last tool phase should stay expanded");
        let p_t3 = folded.find("Closing note.").expect("text3 missing");
        assert!(
            p_t1 < p_tool1 && p_tool1 < p_t2 && p_t2 < p_tool2 && p_tool2 < p_t3,
            "expected chronological order in folded live turn:\n{folded}"
        );

        // OpenAll: both tool rows sit strictly between their surrounding prose blocks.
        let mut expanded_state = AppState::new("/repo/test".into());
        expanded_state.fold_level = FoldLevel::OpenAll;
        expanded_state.chat = Some(chat);
        let expanded = render_text(&expanded_state);
        let e_t1 = expanded.find("First note.").expect("text1 missing");
        let e_tool1 = expanded.find("first.rs").expect("tool1 missing");
        let e_t2 = expanded.find("Middle note.").expect("text2 missing");
        let e_tool2 = expanded.find("second.rs").expect("tool2 missing");
        let e_t3 = expanded.find("Closing note.").expect("text3 missing");
        assert!(
            e_t1 < e_tool1 && e_tool1 < e_t2 && e_t2 < e_tool2 && e_tool2 < e_t3,
            "expected chronological order in expanded live turn:\n{expanded}"
        );
    }

    #[test]
    fn renders_pending_artifact_approval_card_with_audit_and_options() {
        use crate::theme::ThemeMode;
        use axome_protocol::share::{
            ArtifactAuditFinding, ArtifactAuditReport, ArtifactAuditSeverity, ArtifactCsp,
            ArtifactExpiry, ArtifactFileEntry,
        };

        let palette = Palette::with_mode(ThemeMode::Axome);
        let rich = MarkdownRenderer::new(palette);
        let render_text = |state: &AppState| {
            let mut store = ImageStore::for_tests(false, false);
            render_transcript(state, &palette, &rich, 120, 40, &mut store)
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

        let findings: Vec<_> = (1..=6)
            .map(|i| ArtifactAuditFinding {
                severity: if i == 1 {
                    ArtifactAuditSeverity::Block
                } else {
                    ArtifactAuditSeverity::Warning
                },
                kind: format!("secret-{i}"),
                path: format!("src/file-{i}.js"),
                detail: format!("detail-{i}"),
            })
            .collect();
        let approval = axome_protocol::share::ChatArtifactApproval {
            next_version: 2,
            title: "Bench Report".into(),
            suggested_random_id: "rand9".into(),
            default_expiry: ArtifactExpiry::Days7,
            csp: ArtifactCsp::External {
                connect_src: vec!["https://api.example".into()],
                img_src: vec!["https://cdn.example".into()],
                script_src: vec!["https://scripts.example".into()],
            },
            files: vec![
                ArtifactFileEntry {
                    path: "index.html".into(),
                    blake3: "aaa".into(),
                    size: 1024,
                    content_type: "text/html".into(),
                    is_entry: true,
                },
                ArtifactFileEntry {
                    path: "data.json".into(),
                    blake3: "bbb".into(),
                    size: 1024,
                    content_type: "application/json".into(),
                    is_entry: false,
                },
            ],
            total_bytes: 2048,
            audit: ArtifactAuditReport {
                findings,
                scrubbed_paths: 2,
                has_escalation: true,
                escalation_reasons: vec!["external script origin".into()],
            },
            allow_auto_approve: true,
            auto_approve_default: false,
            ..crate::state::test_artifact_approval("pub-1")
        };

        let mut state = AppState::new("/repo/test".into());
        let mut chat = crate::state::test_chat();
        chat.live.artifact_approvals = vec![approval];
        state.install_chat(Box::new(chat));
        state.focus = crate::state::Focus::ArtifactCard;
        state.artifact_draft.as_mut().unwrap().auto_approve = true;

        let out = render_text(&state);
        assert!(
            out.contains("Publish Bench Report · v2"),
            "missing title/version:\n{out}"
        );
        assert!(
            out.contains("Personal (share.example)"),
            "missing host:\n{out}"
        );
        assert!(
            out.contains("2 files · 2.0 KiB"),
            "missing file count/size:\n{out}"
        );
        assert!(
            out.contains("! Audit: external script origin"),
            "missing escalation:\n{out}"
        );
        assert!(
            out.contains("secret-1") && out.contains("src/file-1.js") && out.contains("detail-1"),
            "missing finding row:\n{out}"
        );
        assert!(
            out.contains("secret-5") && !out.contains("secret-6"),
            "findings should cap at 5:\n{out}"
        );
        assert!(out.contains("+1 more"), "missing overflow count:\n{out}");
        assert!(
            out.contains("https://api.example")
                && out.contains("https://cdn.example")
                && out.contains("https://scripts.example"),
            "missing external CSP origins:\n{out}"
        );
        assert!(
            out.contains("2 local paths"),
            "missing scrubbed count:\n{out}"
        );
        assert!(
            out.contains("Auto-approve: [x]"),
            "missing auto-approve toggle:\n{out}"
        );
        assert!(
            out.contains("Slug: (random: rand9"),
            "missing slug prompt:\n{out}"
        );
        assert!(
            out.contains("24h")
                && out.contains("7d")
                && out.contains("30d")
                && out.contains("90d")
                && out.contains("Never"),
            "missing expiry options:\n{out}"
        );
        assert!(out.contains("(Alt+P focus · Enter approve · Space auto-approve · Tab expiry · s slug · Alt+D decline)"), "missing hint:\n{out}");

        // Editing slug swaps shortcut hint.
        state.artifact_draft.as_mut().unwrap().editing_slug = true;
        let out = render_text(&state);
        assert!(
            out.contains("(Enter/Esc done editing slug · Ctrl+U clear)"),
            "missing editing slug hint:\n{out}"
        );
        state.artifact_draft.as_mut().unwrap().editing_slug = false;

        // Scrubbed-only does not print "0 findings" or "Audit: clean".
        let mut scrubbed = crate::state::test_artifact_approval("pub-scrub");
        scrubbed.audit.scrubbed_paths = 1;
        let mut live = state.chat.as_ref().unwrap().live.clone();
        live.artifact_approvals = vec![scrubbed];
        state.apply_chat_event(axome_protocol::chat::ChatEvent::Live {
            live: Box::new(live.clone()),
        });
        let out = render_text(&state);
        assert!(
            !out.contains("0 findings"),
            "scrubbed-only should not print 0 findings:\n{out}"
        );
        assert!(
            !out.contains("Audit: clean"),
            "scrubbed-only should not print Audit: clean:\n{out}"
        );
        assert!(
            out.contains("1 local path"),
            "missing singular scrubbed count:\n{out}"
        );

        // existing_id hides slug input & hint; allow_auto_approve=false hides toggle & hint.
        let mut existing = crate::state::test_artifact_approval("pub-2");
        existing.existing_id = Some("live-id".into());
        existing.allow_auto_approve = false;
        live.artifact_approvals = vec![existing];
        state.apply_chat_event(axome_protocol::chat::ChatEvent::Live {
            live: Box::new(live),
        });
        let out = render_text(&state);
        assert!(out.contains("update live-id"), "missing update id:\n{out}");
        assert!(out.contains("Audit: clean"), "missing clean audit:\n{out}");
        assert!(
            !out.contains("Auto-approve:"),
            "auto-approve should be hidden:\n{out}"
        );
        assert!(
            !out.contains("Slug:"),
            "slug should be hidden for update:\n{out}"
        );
        assert!(
            out.contains("(Alt+P focus · Enter approve · Tab expiry · Alt+D decline)"),
            "hint should omit disabled actions:\n{out}"
        );
    }
}
