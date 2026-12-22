//! Right-rail / split-drawer inspector panels matching desktop Axome:
//! Plan, Files (Session Changes & Snapshot Diffs), Subagents & Teams,
//! Background Jobs, Session/Context/Usage, Toolbox, Memory, and Extensions.

use std::collections::HashSet;

use axome_protocol::{
    axo::{AxoExtensionPhase, AxoExtensions},
    chat::{
        ChatBlock, ChatEntryBody, ChatFileChange, ChatJobKind, ChatJobStatus, ChatOutputStream,
        ChatToolExposure,
    },
    file_diff::GitStatus,
    git::DiffFileContent,
    memory::{MemoryEmbedState, MemoryFactOutcome},
};
use ratatui::text::{Line, Span};
use similar::{ChangeTag, TextDiff};

use crate::markdown::MarkdownRenderer;
use crate::state::{
    change_display_path, thinking_label, tier_label, AppState, DrawerKind, DrawerTarget, Focus,
};
use crate::theme::{
    join_spans, pad_line, scrollbar_thumb, truncate_line, truncate_str, wrap_line, wrap_text,
    Palette, Surface,
};
use crate::transcript::{first_line_preview, format_tokens};

pub struct DrawerLayout {
    pub rows: Vec<Line<'static>>,
    pub tab_hitboxes: Vec<(usize, usize, DrawerKind)>,
    /// Selectable items, in order, with their unscrolled body line numbers.
    pub targets: Vec<(usize, DrawerTarget)>,
    /// Index into `targets`.
    pub selected: Option<usize>,
    pub scroll: usize,
    pub body_height: usize,
}

#[derive(Default)]
struct DrawerBody {
    lines: Vec<Line<'static>>,
    targets: Vec<(usize, DrawerTarget)>,
}

impl DrawerBody {
    fn push(&mut self, line: impl Into<Line<'static>>) {
        self.lines.push(line.into());
    }

    fn selectable(&mut self, line: impl Into<Line<'static>>, target: DrawerTarget) {
        self.targets.push((self.lines.len(), target));
        self.push(line);
    }
}

/// Renders the inspector at exact `(width, height)` with drawer-relative tab hitboxes.
pub fn render_drawer(
    state: &AppState,
    palette: &Palette,
    rich: &MarkdownRenderer,
    width: u16,
    height: usize,
) -> DrawerLayout {
    let w = usize::from(width);
    let inner_w = w.saturating_sub(2);
    let focused = state.focus == Focus::Drawer;

    let seam = if state.drawer.dragging_divider {
        palette.accent("┃")
    } else if focused {
        palette.border_focus("▎")
    } else {
        palette.border("│")
    };

    // Row 0: scrollable clickable tab strip keeping the active tab in view.
    let all_tabs = DrawerKind::ALL;
    let active_idx = all_tabs
        .iter()
        .position(|k| *k == state.drawer.active)
        .unwrap_or(0);
    let tab_widths: Vec<usize> = all_tabs.iter().map(|k| k.title().len() + 2).collect();
    let total_tabs_w: usize = tab_widths.iter().sum();

    let (start_idx, end_idx) = if total_tabs_w <= inner_w {
        (0, all_tabs.len())
    } else {
        // Reserve up to 2 columns for `‹` / `›` overflow indicators.
        let budget = inner_w.saturating_sub(2).max(1);
        let mut s = active_idx;
        let mut e = active_idx + 1;
        let mut used = tab_widths[active_idx];
        loop {
            let mut grew = false;
            if e < all_tabs.len() && used + tab_widths[e] <= budget {
                used += tab_widths[e];
                e += 1;
                grew = true;
            }
            if s > 0 && used + tab_widths[s - 1] <= budget {
                s -= 1;
                used += tab_widths[s];
                grew = true;
            }
            if !grew {
                break;
            }
        }
        (s, e)
    };

    let mut tab_spans: Vec<Span<'static>> = Vec::new();
    let mut tab_hitboxes = Vec::new();
    let mut col = 2usize; // seam (1) + space (1)
    if start_idx > 0 {
        tab_spans.push(palette.muted("‹"));
        col += 1;
    }
    for (idx, &kind) in all_tabs[start_idx..end_idx].iter().enumerate() {
        let raw_label = format!(" {} ", kind.title());
        let lw = tab_widths[start_idx + idx];
        if height != 0 && col < w {
            tab_hitboxes.push((col, (col + lw).min(w), kind));
        }
        col += lw;
        if kind == state.drawer.active {
            tab_spans.push(palette.user_badge(raw_label));
        } else {
            tab_spans.push(palette.muted(raw_label));
        }
    }
    if end_idx < all_tabs.len() {
        tab_spans.push(palette.muted("›"));
    }
    let mut hdr_spans = vec![seam.clone(), Span::raw(" ")];
    hdr_spans.extend(pad_line(Line::from(tab_spans), inner_w).spans);
    let header = palette.surface_line(Line::from(hdr_spans), Surface::Drawer, w);

    let mut sep_spans = vec![seam.clone(), Span::raw(" ")];
    sep_spans.extend(palette.divider(inner_w).spans);
    let sep = palette.surface_line(Line::from(sep_spans), Surface::Drawer, w);

    let content_w = inner_w.saturating_sub(1);
    let mut body = DrawerBody::default();
    if content_w != 0 {
        match state.drawer.active {
            DrawerKind::Plan => render_plan_tab(state, palette, rich, content_w, &mut body.lines),
            DrawerKind::Changes => render_changes_tab(state, palette, content_w, &mut body),
            DrawerKind::Subagents => {
                render_subagents_tab(state, palette, rich, content_w, &mut body)
            }
            DrawerKind::Jobs => render_jobs_tab(state, palette, content_w, &mut body),
            DrawerKind::Session => render_session_tab(state, palette, content_w, &mut body.lines),
            DrawerKind::Toolbox => render_toolbox_tab(state, palette, content_w, &mut body.lines),
            DrawerKind::Notes => render_notes_tab(state, palette, content_w, &mut body),
            DrawerKind::Memory => render_memory_tab(state, palette, content_w, &mut body.lines),
            DrawerKind::Extensions => render_extensions_tab(state, palette, content_w, &mut body),
        }
    }

    let body_height = height.saturating_sub(3);
    let selected = state.drawer.selection_index(&body.targets);
    let selected_line = selected.map(|i| body.targets[i].0);
    let max_scroll = body.lines.len().saturating_sub(body_height);
    let mut scroll = state.drawer.current_scroll().min(max_scroll);
    if let Some(line) = selected_line.filter(|_| state.drawer.follow_selection && body_height > 0) {
        scroll = scroll.clamp((line + 1).saturating_sub(body_height), line);
    }
    let thumb = scrollbar_thumb(scroll, body.lines.len(), body_height);

    let mut rows = Vec::with_capacity(height);
    if height > 0 {
        rows.push(header);
    }
    if height > 1 {
        rows.push(sep);
    }
    for row_i in 0..body_height {
        let line_idx = scroll + row_i;
        let raw_line = body.lines.get(line_idx).cloned().unwrap_or_default();
        let content_line = if selected_line == Some(line_idx) {
            palette.selected_line(raw_line, content_w)
        } else {
            pad_line(raw_line, content_w)
        };
        let bar = if let Some((ts, te)) = thumb {
            if row_i >= ts && row_i < te {
                palette.accent_soft("┃")
            } else {
                palette.muted("│")
            }
        } else {
            Span::raw(" ")
        };
        let mut full_spans = vec![seam.clone(), Span::raw(" ")];
        full_spans.extend(content_line.spans);
        full_spans.push(bar);
        rows.push(palette.surface_line(Line::from(full_spans), Surface::Drawer, w));
    }
    if height > 2 {
        let size_label = if state.drawer.maximized {
            "full".to_owned()
        } else {
            format!("{}%", state.drawer.width_pct)
        };
        let footer_hint = if focused {
            format!("←/→ tabs · Tab sub · </> resize ({size_label}) · m full · Esc back")
        } else {
            format!("Drag seam or </> resize ({size_label}) · Ctrl+D close")
        };
        let mut foot_spans = vec![seam, Span::raw(" ")];
        foot_spans.extend(pad_line(Line::from(palette.muted(footer_hint)), inner_w).spans);
        rows.push(palette.surface_line(Line::from(foot_spans), Surface::Drawer, w));
    }
    DrawerLayout {
        rows,
        tab_hitboxes,
        targets: body.targets,
        selected,
        scroll,
        body_height,
    }
}

#[derive(Clone, Debug)]
pub struct SnapshotDiff {
    title: String,
    lines: Vec<(DiffLineKind, String)>,
}

#[derive(Clone, Copy, Debug)]
enum DiffLineKind {
    Header,
    Hunk,
    Inserted,
    Deleted,
    Context,
    Warning,
    Unchanged,
}

/// Computes the unified diff once, independently of drawer width and theme.
pub fn snapshot_diff(title: String, diff: &DiffFileContent) -> SnapshotDiff {
    if diff.binary {
        let warning = format!("{title}: binary file (no text diff)");
        return SnapshotDiff {
            title,
            lines: vec![(DiffLineKind::Warning, warning)],
        };
    }
    let old = diff.old_content.as_deref().unwrap_or("");
    let new = diff.new_content.as_deref().unwrap_or("");
    let text_diff = TextDiff::from_lines(old, new);

    let mut lines = vec![
        (DiffLineKind::Header, format!("--- a/{title}")),
        (DiffLineKind::Header, format!("+++ b/{title}")),
    ];

    for group in text_diff.grouped_ops(3) {
        if let (Some(first), Some(last)) = (group.first(), group.last()) {
            let old_start = first.old_range().start + 1;
            let old_len = last.old_range().end - first.old_range().start;
            let new_start = first.new_range().start + 1;
            let new_len = last.new_range().end - first.new_range().start;
            lines.push((
                DiffLineKind::Hunk,
                format!("@@ -{old_start},{old_len} +{new_start},{new_len} @@"),
            ));
        }
        for op in group {
            for change in text_diff.iter_changes(&op) {
                let raw = change.value().trim_end_matches(['\r', '\n']);
                lines.push(match change.tag() {
                    ChangeTag::Delete => (DiffLineKind::Deleted, format!("-{raw}")),
                    ChangeTag::Insert => (DiffLineKind::Inserted, format!("+{raw}")),
                    ChangeTag::Equal => (DiffLineKind::Context, format!(" {raw}")),
                });
            }
        }
    }
    if lines.len() == 2 {
        lines.push((
            DiffLineKind::Unchanged,
            "(no textual differences)".to_owned(),
        ));
    }
    SnapshotDiff { title, lines }
}

fn render_plan_tab(
    state: &AppState,
    palette: &Palette,
    rich: &MarkdownRenderer,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let Some(chat) = state.chat.as_ref() else {
        out.push(Line::from(palette.dim("No active session.")));
        return;
    };
    let active_mode = chat.live.selected.mode.as_deref();
    out.push(Line::from(vec![
        palette.accent("Plan"),
        Span::raw(" "),
        palette.muted(format!("mode: {}", active_mode.unwrap_or("none"))),
    ]));
    out.push(Line::default());
    let target = state.plan_preview_target();

    if let Some(draft) = state.review_draft.as_ref().filter(|d| d.is_plan) {
        out.push(Line::from(palette.warn("Plan ready for review")));
        out.push(Line::from(vec![
            Span::raw("Save as: "),
            palette.accent_soft(draft.save_as.as_str()),
        ]));
        out.push(Line::from(palette.muted(
            "Actions: Alt+R focus card · e $EDITOR · 1 Work · 2 Compact&Work · 3 New Session · 4 Save",
        )));
        out.push(palette.divider(w));
        render_plan_preview(state, target, palette, rich, w, out);
    } else if let Some(local) = state.local_files.as_ref() {
        if target.is_none() {
            out.push(Line::from(palette.dim("No active plan draft.")));
            out.push(Line::from(palette.muted(
                "Run /plan, /plan:roadmap, or /plan:step to start planning.",
            )));
        } else {
            out.push(Line::from(palette.dim("local:// markdown drafts:")));
            for f in local.files.iter().filter(|f| f.path.ends_with(".md")) {
                out.push(Line::from(vec![
                    Span::raw("  "),
                    palette.accent_soft(f.path.as_str()),
                    Span::raw(format!(" ({} B)", f.size)),
                ]));
            }
            out.push(palette.divider(w));
            render_plan_preview(state, target, palette, rich, w, out);
        }
    } else {
        out.push(Line::from(palette.dim(
            "Start /plan, /plan:roadmap, or /plan:step to draft a plan.",
        )));
    }
}

fn render_plan_preview(
    state: &AppState,
    target: Option<crate::state::PlanTarget<&str>>,
    palette: &Palette,
    rich: &MarkdownRenderer,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    if let Some(text) = target.and_then(|target| state.plan_preview_text(target)) {
        rich.append(text, w, 0, out);
    } else {
        out.push(Line::from(palette.dim("Plan draft unavailable.")));
    }
}

fn render_changes_tab(state: &AppState, palette: &Palette, w: usize, body: &mut DrawerBody) {
    // Sub-tabs: Edited | Local | Read
    let sub: Vec<Span<'static>> = ["Edited", "Local", "Read"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            if i == state.drawer.files_tab {
                palette.chip(format!(" {name} "))
            } else {
                palette.muted(format!(" {name} "))
            }
        })
        .collect();
    let mut sub_spans = join_spans(sub, Span::raw(" ")).spans;
    sub_spans.push(Span::raw("  "));
    sub_spans.push(palette.muted("(Tab switch)"));
    body.push(Line::from(sub_spans));
    body.push(Line::default());

    if let Some(diff) = state.drawer.active_diff.as_ref() {
        body.push(Line::from(vec![
            palette.accent(format!("Diff: {}", diff.title)),
            Span::raw("  "),
            palette.muted("(Backspace back)"),
        ]));
        body.push(palette.divider(w));
        for (kind, text) in &diff.lines {
            let style = match kind {
                DiffLineKind::Header => palette.style_accent_soft(),
                DiffLineKind::Hunk => palette.style_accent(),
                DiffLineKind::Inserted => palette.style_ok(),
                DiffLineKind::Deleted => palette.style_err(),
                DiffLineKind::Context => palette.style_muted(),
                DiffLineKind::Warning => palette.style_warn(),
                DiffLineKind::Unchanged => palette.style_dim(),
            };
            for wrapped in wrap_text(text, w) {
                body.push(Line::from(Span::styled(wrapped, style)));
            }
        }
        return;
    }

    match state.drawer.files_tab {
        0 => {
            let files: &[ChatFileChange] = state
                .changes
                .as_ref()
                .map(|c| c.session.as_slice())
                .unwrap_or(&[]);
            if files.is_empty() {
                body.push(palette.dim("No files edited in this session yet."));
                return;
            }
            for f in files {
                let code = match f.status {
                    GitStatus::Added => "A",
                    GitStatus::Deleted => "D",
                    _ => "M",
                };
                let counts = match (f.additions, f.deletions) {
                    (Some(a), Some(d)) => format!(" +{a} -{d}"),
                    _ => String::new(),
                };
                let mut tags = Vec::new();
                if f.observed {
                    tags.push("cmd");
                }
                if f.unfinished {
                    tags.push("unfinished");
                }
                if f.binary {
                    tags.push("binary");
                }
                let tag_s = if tags.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", tags.join(","))
                };
                let display = change_display_path(f, &state.folder, state.session_id());
                body.selectable(
                    format!("{code} {display}{counts}{tag_s}"),
                    DrawerTarget::Edited(f.key.clone()),
                );
            }
            body.push(Line::default());
            body.push(palette.muted("Enter view snapshot diff · e open in $EDITOR"));
        }
        1 => {
            let Some(local) = state.local_files.as_ref() else {
                body.push(palette.dim("No local:// files."));
                return;
            };
            if local.files.is_empty() {
                body.push(palette.dim("No local:// files yet."));
                return;
            }
            for f in &local.files {
                body.selectable(
                    format!("{}  ({} B)", f.path, f.size),
                    DrawerTarget::Local(f.path.clone()),
                );
            }
            body.push(Line::default());
            body.push(palette.muted("Enter / e open in $EDITOR"));
        }
        _ => {
            let mut reads = HashSet::new();
            if let Some(chat) = state.chat.as_ref() {
                for entry in &chat.entries {
                    let ChatEntryBody::Assistant { blocks, .. } = &entry.body else {
                        continue;
                    };
                    for block in blocks {
                        let ChatBlock::ToolCall {
                            name, arguments, ..
                        } = block
                        else {
                            continue;
                        };
                        if name == "read" {
                            if let Some(path) = arguments.get("path").and_then(|v| v.as_str()) {
                                if reads.insert(path) {
                                    body.selectable(
                                        path.to_owned(),
                                        DrawerTarget::Read(path.to_owned()),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            if reads.is_empty() {
                body.push(palette.dim("No read files recorded."));
            }
        }
    }
}

fn render_subagents_tab(
    state: &AppState,
    palette: &Palette,
    rich: &MarkdownRenderer,
    w: usize,
    body: &mut DrawerBody,
) {
    let Some(chat) = state.chat.as_ref() else {
        body.push(palette.dim("No active session."));
        return;
    };

    if let Some(child) = state.drawer.inspected_child_state.as_ref() {
        let out = &mut body.lines;
        out.push(Line::from(vec![
            palette.accent(format!(
                "Child: {}",
                &child.session_id[..child.session_id.len().min(10)]
            )),
            Span::raw("  "),
            palette.muted("(Backspace list · x stop · r resume)"),
        ]));
        out.push(Line::from(palette.dim(format!(
            "Model: {} · {}",
            child.live.selected.model.as_deref().unwrap_or("?"),
            if child.live.running {
                "running"
            } else {
                "idle"
            }
        ))));
        out.push(palette.divider(w));
        for entry in &child.entries {
            match &entry.body {
                ChatEntryBody::User { parts, from, .. } => {
                    let who = match from {
                        Some(axome_protocol::chat::ChatSender::Agent { name }) => {
                            name.as_deref().unwrap_or("parent agent")
                        }
                        _ => "user",
                    };
                    let txt: String = parts
                        .iter()
                        .filter_map(|p| match p {
                            axome_protocol::chat::ChatPart::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    out.push(Line::from(palette.accent_soft(format!(
                        "[{who}] {}",
                        first_line_preview(&txt, w.saturating_sub(10))
                    ))));
                }
                ChatEntryBody::Assistant { blocks, .. } => {
                    for b in blocks {
                        if let axome_protocol::chat::ChatBlock::Text { text } = b {
                            if !text.trim().is_empty() {
                                rich.append(text.trim(), w, 0, out);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        return;
    }

    let jobs = &chat.live.jobs;
    let child_count = jobs
        .iter()
        .filter(|j| matches!(j.kind, ChatJobKind::Child { .. }))
        .count();
    if child_count == 0 {
        body.push(palette.dim("No subagents or teams in this session."));
        return;
    }
    body.push(palette.accent(format!("Subagents & Teams ({child_count})")));
    body.push(Line::default());
    for job in jobs {
        if let ChatJobKind::Child {
            session_id,
            agent,
            model,
            team,
            progress,
            unread_mail,
        } = &job.kind
        {
            let team_name = team
                .as_ref()
                .map(|t| format!("team:{}/{}", t.name.as_deref().unwrap_or(&t.id), t.member));
            let name = team_name
                .as_deref()
                .or(agent.as_deref())
                .unwrap_or("subagent");
            let prog = progress
                .as_ref()
                .map(|p| format!(" t{}/{}", p.turns, p.max_turns))
                .unwrap_or_default();
            let mail = if *unread_mail > 0 {
                format!(" mail:{unread_mail}")
            } else {
                String::new()
            };
            let row = format!(
                "{} {name} ({model}){prog}{mail}",
                job_status_glyph(job.status)
            );
            body.selectable(row, DrawerTarget::Child(session_id.clone()));
        }
    }
    body.push(Line::default());
    body.push(palette.muted("Enter inspect live · x stop · r resume"));
}

fn render_jobs_tab(state: &AppState, palette: &Palette, w: usize, body: &mut DrawerBody) {
    let Some(chat) = state.chat.as_ref() else {
        body.push(palette.dim("No active session."));
        return;
    };
    let jobs = &chat.live.jobs;
    let job_count = jobs
        .iter()
        .filter(|j| !matches!(j.kind, ChatJobKind::Child { .. }))
        .count();
    body.push(palette.accent(format!("Background Jobs ({job_count})")));
    body.push(Line::default());

    if job_count == 0 {
        body.push(palette.dim("No background commands or scripts."));
        if chat.live.tools.iter().any(|t| t.name == "bash") {
            body.push(palette.warn("Press 'b' to background the active bash call."));
        }
        return;
    }

    for job in jobs {
        let label = match &job.kind {
            ChatJobKind::Command { command, .. } => {
                format!("cmd: {}", first_line_preview(command, w.saturating_sub(10)))
            }
            ChatJobKind::Script { label, .. } => format!("script: {label}"),
            ChatJobKind::Child { .. } => continue,
        };
        let row = format!("{} {label}", job_status_glyph(job.status));
        body.selectable(row, DrawerTarget::Job(job.id.clone()));
    }
    body.push(Line::default());
    body.push(palette.muted("Enter stream output · x kill · b background bash · w resume wakes"));

    if let Some(output) = state
        .drawer
        .job_watch
        .as_ref()
        .and_then(|watch| watch.output.as_ref())
    {
        let out = &mut body.lines;
        out.push(palette.divider(w));
        if output.truncated {
            out.push(Line::from(palette.warn("(output capped at 128 KB tail)")));
        }
        if output.capture_failed {
            out.push(Line::from(palette.err("(output capture incomplete)")));
        }
        for chunk in &output.chunks {
            for line in chunk.text.lines() {
                let style = if chunk.stream == ChatOutputStream::Stderr {
                    palette.style_err()
                } else {
                    palette.style_dim()
                };
                for wrapped in wrap_text(line, w) {
                    out.push(Line::from(Span::styled(wrapped, style)));
                }
            }
        }
    }
}

fn render_session_tab(state: &AppState, palette: &Palette, w: usize, out: &mut Vec<Line<'static>>) {
    let Some(chat) = state.chat.as_ref() else {
        out.push(Line::from(palette.dim("No active session.")));
        return;
    };
    let title = chat.live.title.as_deref().unwrap_or("(untitled chat)");
    out.push(Line::from(palette.accent(title)));
    out.push(Line::from(palette.muted(format!(
        "ID: {} · {}",
        &chat.session_id[..chat.session_id.len().min(12)],
        if chat.live.running { "running" } else { "idle" }
    ))));
    let sel_model = chat.live.selected.model.as_deref();
    match &chat.backend {
        axome_protocol::chat::ChatBackend::Native => {}
        axome_protocol::chat::ChatBackend::Driven => {
            out.push(Line::from(palette.muted("Backend: driven")));
        }
        axome_protocol::chat::ChatBackend::Driver { driver } => {
            let via = chat
                .live
                .available_models
                .iter()
                .find(|m| Some(m.selector.as_str()) == sel_model)
                .and_then(|m| m.via.as_deref());
            let label = match via {
                Some(via) => format!("Backend: {driver} ({via})"),
                None => format!("Backend: {driver}"),
            };
            out.push(Line::from(palette.accent_soft(label)));
        }
    }
    out.push(Line::default());

    let sel = &chat.live.selected;
    out.push(Line::from(format!(
        "Persona: {}",
        sel.agent.as_deref().unwrap_or("Default")
    )));
    out.push(Line::from(format!(
        "Mode:    {}",
        sel.mode.as_deref().unwrap_or("none")
    )));
    out.push(Line::from(format!(
        "Model:   {}",
        sel.model.as_deref().unwrap_or("(unset)")
    )));
    out.push(Line::from(format!(
        "Effort:  {} · Tier: {}",
        sel.thinking.map_or("n/a", thinking_label),
        sel.applied_service_tier.map_or("n/a", tier_label)
    )));
    out.push(Line::default());

    // Context meter.
    let stats = &chat.live.stats;
    let ctx_pct = if stats.context_window > 0 {
        ((stats.context_tokens as f64 / stats.context_window as f64) * 100.0).min(100.0)
    } else {
        0.0
    };
    out.push(Line::from(palette.accent_soft("Context")));
    out.push(Line::from(format!(
        "{} / {} ({:.0}%)",
        format_tokens(stats.context_tokens),
        format_tokens(stats.context_window),
        ctx_pct
    )));
    out.push(render_bar(ctx_pct / 100.0, w.saturating_sub(2), palette));
    if let Some(trig) = stats.context_trigger {
        out.push(Line::from(
            palette.muted(format!("Auto-compact trigger: {}", format_tokens(trig))),
        ));
    }

    if let Some(details) = state.context_details.as_ref() {
        let prompt_chars: usize = details.prompt.iter().map(|p| p.body.len()).sum();
        let file_chars: usize = details.context_files.iter().map(|f| f.content.len()).sum();
        out.push(Line::from(palette.dim(format!(
            "  Instructions: ~{} tok ({} sections, {} files)",
            format_tokens(((prompt_chars + file_chars) / 4) as u64),
            details.prompt.len(),
            details.context_files.len()
        ))));
        out.push(Line::from(palette.dim(format!(
            "  Tools: {} declared ({} direct)",
            chat.session_tools.len(),
            chat.session_tools
                .iter()
                .filter(|t| t.exposure == ChatToolExposure::Direct)
                .count()
        ))));
    }
    out.push(Line::default());

    // Usage & Cost.
    out.push(Line::from(palette.accent_soft("Usage")));
    let u = &stats.usage;
    out.push(Line::from(format!(
        "Root: {} in · {} out · {} cache",
        format_tokens(u.input),
        format_tokens(u.output),
        format_tokens(u.cache_read)
    )));
    if let Some(tree) = stats.tree.as_ref() {
        out.push(Line::from(format!(
            "Tree: {} total (incl. subagents)",
            format_tokens(tree.total_tokens)
        )));
    }
    if let Some(cost) = stats.tree.as_ref().and_then(|t| t.cost).or(u.cost) {
        out.push(Line::from(format!("Cost: ${cost:.4}")));
    }

    // Nix environment quick summary.
    if let Some(nix) = state.nix.as_ref() {
        out.push(Line::default());
        out.push(Line::from(palette.accent_soft("Nix Environment")));
        if let Some(sel_nix) = nix.selected.as_ref() {
            out.push(Line::from(format!(
                "{} ({})",
                sel_nix.nix_file,
                sel_nix.status.as_str()
            )));
        } else if !nix.detected_files.is_empty() {
            out.push(Line::from(palette.dim(format!(
                "Detected: {} (/nix to activate)",
                nix.detected_files.join(", ")
            ))));
        } else {
            out.push(Line::from(palette.muted("None detected")));
        }
    }

    out.push(Line::default());
    let mut hints = vec!["g regen title"];
    if chat.capabilities.can_compact {
        hints.push("c compact");
    }
    if chat.capabilities.can_fork_leaf || chat.capabilities.can_fork_at_entry {
        hints.push("f fork latest");
    }
    hints.push("/nix");
    hints.push("/worktree");
    out.push(Line::from(palette.muted(hints.join(" · "))));
}

fn render_toolbox_tab(state: &AppState, palette: &Palette, w: usize, out: &mut Vec<Line<'static>>) {
    let Some(chat) = state.chat.as_ref() else {
        out.push(Line::from(palette.dim("No active session.")));
        return;
    };
    let tabs = ["Tools", "Skills", "Agents", "Modes", "Keywords", "Diags"];
    let spans: Vec<Span<'static>> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if i == state.drawer.toolbox_tab {
                palette.chip(format!(" {t} "))
            } else {
                palette.muted(format!(" {t} "))
            }
        })
        .collect();
    out.push(truncate_line(Line::from(spans), w, Some("…")));
    out.push(Line::from(palette.muted("(Tab switch catalog)")));
    out.push(Line::default());

    match state.drawer.toolbox_tab {
        0 => {
            for tool in &chat.session_tools {
                let exp = match (tool.exposure, tool.promoted) {
                    (ChatToolExposure::Direct, _) => "direct",
                    (ChatToolExposure::Deferred, true) => "promoted",
                    (ChatToolExposure::Deferred, false) => "deferred",
                };
                let lock = if tool.allowed_in_mode {
                    ""
                } else {
                    " [restricted]"
                };
                out.push(Line::from(vec![
                    palette.accent_soft(tool.name.as_str()),
                    Span::raw(" "),
                    palette.muted(format!("({exp}){lock}")),
                ]));
                if !tool.summary.is_empty() {
                    out.push(Line::from(vec![
                        Span::raw("  "),
                        palette.dim(truncate_str(&tool.summary, w.saturating_sub(2), Some("…"))),
                    ]));
                }
            }
        }
        1 => {
            for s in &chat.toolbox.skills {
                out.push(Line::from(vec![
                    palette.accent_soft(s.name.as_str()),
                    Span::raw(" - "),
                    palette.dim(s.description.as_str()),
                ]));
            }
            if chat.toolbox.skills.is_empty() {
                out.push(Line::from(palette.dim("No skills loaded.")));
            }
        }
        2 => {
            for a in &chat.toolbox.agents {
                let model = a.model.as_deref().unwrap_or("inherit");
                let ro = if a.bash_read_only { " ro-bash" } else { "" };
                out.push(Line::from(vec![
                    palette.accent_soft(a.name.as_str()),
                    Span::raw(format!(" ({model}{ro})")),
                ]));
                out.push(Line::from(vec![
                    Span::raw("  "),
                    palette.dim(truncate_str(&a.description, w.saturating_sub(2), Some("…"))),
                ]));
            }
        }
        3 => {
            for m in &chat.toolbox.modes {
                let plan = if m.plan { " [plan]" } else { "" };
                out.push(Line::from(vec![
                    Span::raw("/"),
                    palette.accent_soft(m.name.as_str()),
                    Span::raw(plan),
                ]));
                out.push(Line::from(vec![
                    Span::raw("  "),
                    palette.dim(truncate_str(&m.description, w.saturating_sub(2), Some("…"))),
                ]));
            }
        }
        4 => {
            for k in &chat.toolbox.keywords {
                out.push(Line::from(vec![
                    palette.keyword_chip(format!(" {} ", k.name)),
                    Span::raw(" - "),
                    palette.dim(k.description.as_str()),
                ]));
            }
        }
        _ => {
            if chat.toolbox.diagnostics.is_empty() {
                out.push(Line::from(palette.ok("No catalog diagnostics.")));
            } else {
                for d in &chat.toolbox.diagnostics {
                    out.extend(wrap_line(Line::from(palette.warn(d.as_str())), w));
                }
            }
        }
    }
}

fn render_notes_tab(state: &AppState, palette: &Palette, w: usize, body: &mut DrawerBody) {
    let open: Vec<_> = state.notes.iter().filter(|n| !n.archived).collect();
    let archived_count = state.notes.len().saturating_sub(open.len());

    body.push(Line::from(vec![
        palette.accent_soft(format!("Folder Notes ({})", open.len())),
        Span::raw("  "),
        palette.muted(if archived_count > 0 {
            format!("{archived_count} archived")
        } else {
            String::new()
        }),
    ]));
    body.push(palette.muted("Enter add note:// to prompt · n jot note · a archive · d delete"));
    body.push(palette.divider(w));

    if open.is_empty() {
        body.push(palette.dim("No open notes for this folder. Press n to jot one."));
        return;
    }

    let mut ordered = open;
    ordered.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    for note in ordered {
        let pin = if note.pinned { "★ " } else { "" };
        let tags = if note.tags.is_empty() {
            String::new()
        } else {
            format!(
                "  {}",
                note.tags
                    .iter()
                    .map(|t| format!("#{t}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        };
        let comments = if note.comments.is_empty() {
            String::new()
        } else {
            format!(
                "  ({} comment{})",
                note.comments.len(),
                if note.comments.len() == 1 { "" } else { "s" }
            )
        };
        body.selectable(
            truncate_str(
                &format!("{pin}{}{tags}{comments}", note.title),
                w,
                Some("…"),
            ),
            DrawerTarget::Note(note.id.clone()),
        );
    }
}

fn render_memory_tab(state: &AppState, palette: &Palette, w: usize, out: &mut Vec<Line<'static>>) {
    out.push(Line::from(palette.accent("Long-Term Memory")));
    let Some(status) = state.memory_status.as_ref() else {
        out.push(Line::from(palette.dim("Memory status not loaded yet.")));
        return;
    };
    if !status.enabled {
        out.push(Line::from(
            palette.dim("Memory is disabled in ~/.config/axome/settings.jsonc."),
        ));
        return;
    }
    let embed = match status.embed.state {
        MemoryEmbedState::Ready => palette.ok("semantic ready"),
        MemoryEmbedState::Downloading => palette.warn("downloading model…"),
        MemoryEmbedState::Disabled => palette.dim("keyword-only"),
        MemoryEmbedState::Missing => palette.warn("model missing"),
        MemoryEmbedState::Failed => palette.err("embed failed"),
    };
    out.push(Line::from(vec![
        Span::raw(format!(
            "Bank: {} · ",
            state.memory_bank.as_deref().unwrap_or("main")
        )),
        embed,
    ]));
    for b in &status.banks {
        let def = if b.default { " (default)" } else { "" };
        out.push(Line::from(
            palette.dim(format!("  {} - {} notes{def}", b.name, b.notes)),
        ));
    }
    out.push(Line::default());
    out.push(Line::from(palette.accent_soft("Recent Captures")));
    if state.memory_captures.is_empty() {
        out.push(Line::from(
            palette.dim("No captures recorded for this session yet."),
        ));
    } else {
        for run in state.memory_captures.iter().take(6) {
            let status_s = if let Some(err) = run.error.as_deref() {
                palette.err(err)
            } else if run.ended_at.is_none() {
                palette.accent("capturing…")
            } else {
                palette.ok(format!("{} fact(s)", run.facts.len()))
            };
            out.push(Line::from(vec![
                Span::raw(format!("  {} · ", run.bank)),
                status_s,
            ]));
            for fact in run.facts.iter().take(5) {
                let tag = match fact.outcome {
                    MemoryFactOutcome::New => palette.ok("+"),
                    MemoryFactOutcome::Updated => palette.warn("~"),
                    MemoryFactOutcome::Known => palette.muted("="),
                };
                let rev = if fact.reverted { " [reverted]" } else { "" };
                let line = Line::from(vec![
                    Span::raw("    "),
                    tag,
                    Span::raw(format!(" [{}] {}{rev}", fact.category, fact.text)),
                ]);
                out.extend(wrap_line(line, w));
            }
        }
    }
}

fn render_extensions_tab(state: &AppState, palette: &Palette, w: usize, body: &mut DrawerBody) {
    body.push(palette.accent("Axo Extensions"));
    let Some(exts): Option<&AxoExtensions> = state.extensions.as_ref() else {
        body.push(palette.dim("Loading extension state…"));
        return;
    };
    let bun = exts.bun.path.as_deref().unwrap_or("not found");
    body.push(palette.muted(format!("Bun: {bun}")));
    body.push(Line::default());

    let project = exts
        .project
        .iter()
        .flat_map(|p| p.items.iter().map(move |e| (Some(p.folder.as_str()), e)));
    let mut extensions = exts
        .host
        .iter()
        .map(|e| (None, e))
        .chain(project)
        .peekable();
    if extensions.peek().is_none() {
        body.push(palette.dim("No extensions configured."));
    }
    for (folder, ext) in extensions {
        let phase = match ext.phase {
            Some(AxoExtensionPhase::Ready) => "ready",
            Some(AxoExtensionPhase::Starting) => "starting",
            Some(AxoExtensionPhase::Installing) => "installing",
            Some(AxoExtensionPhase::Restarting) => "restarting",
            Some(AxoExtensionPhase::Unavailable) => "unavailable",
            Some(AxoExtensionPhase::Disabled) => "disabled",
            Some(AxoExtensionPhase::Cold) | None => {
                if ext.enabled {
                    "cold"
                } else {
                    "off"
                }
            }
        };
        let scope = if folder.is_some() { "proj" } else { "host" };
        body.selectable(
            format!("[{scope}] {} ({phase})", ext.id),
            DrawerTarget::Extension {
                folder: folder.map(str::to_owned),
                id: ext.id.clone(),
            },
        );
        if let Some(prob) = ext.problem.as_ref() {
            body.lines.extend(wrap_line(
                Line::from(palette.err(format!("  ! {}", prob.message))),
                w,
            ));
        }
    }
    body.push(Line::default());
    body.push(palette.muted("r retry selected · R reload selected"));
}

fn job_status_glyph(status: ChatJobStatus) -> &'static str {
    match status {
        ChatJobStatus::Queued => "◌",
        ChatJobStatus::Running | ChatJobStatus::HelpersRunning => "●",
        ChatJobStatus::Finished => "✓",
        ChatJobStatus::Failed => "✗",
        ChatJobStatus::Interrupted => "⊘",
    }
}

fn render_bar(fraction: f64, width: usize, palette: &Palette) -> Line<'static> {
    let w = width.clamp(8, 36);
    let filled = ((fraction.clamp(0.0, 1.0)) * w as f64).round() as usize;
    let empty = w.saturating_sub(filled);
    let fill_str = "█".repeat(filled);
    let colored = if fraction >= 0.85 {
        palette.err(fill_str)
    } else if fraction >= 0.65 {
        palette.warn(fill_str)
    } else {
        palette.accent(fill_str)
    };
    Line::from(vec![
        Span::raw("["),
        colored,
        palette.muted("░".repeat(empty)),
        Span::raw("]"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{line_plain_text, ColorDepth, TerminalCaps, ThemeMode};
    use ratatui::style::Color;

    fn diff_state(old: &str, new: &str) -> AppState {
        let mut state = AppState::new("project".to_owned());
        state.drawer.active = DrawerKind::Changes;
        state.drawer.active_diff = Some(snapshot_diff(
            "example.txt".to_owned(),
            &DiffFileContent {
                old_content: Some(old.to_owned()),
                new_content: Some(new.to_owned()),
                binary: false,
            },
        ));
        state
    }

    #[test]
    fn snapshot_diff_reflows_at_actual_drawer_width() {
        let text = "abcdefghijklmnopqrstuvwxyz0123456789";
        let state = diff_state("old\n", &format!("{text}\n"));
        let palette = Palette {
            caps: TerminalCaps {
                plain: true,
                unicode: true,
                color_depth: ColorDepth::None,
            },
            mode: ThemeMode::Axome,
            folder_tone: None,
        };
        let rich = MarkdownRenderer::plain();
        let wide = render_drawer(&state, &palette, &rich, 60, 20);
        let narrow = render_drawer(&state, &palette, &rich, 16, 20);

        let wide_line = format!("│ +{text}");
        assert!(wide
            .rows
            .iter()
            .any(|row| line_plain_text(row).trim_end() == wide_line));
        assert!(narrow.rows.iter().all(|row| row.width() == 16));
        let fragments: Vec<String> = narrow.rows[2..narrow.rows.len() - 1]
            .iter()
            .map(|row| {
                line_plain_text(row)
                    .strip_prefix("│ ")
                    .unwrap()
                    .trim_end()
                    .to_owned()
            })
            .skip_while(|line| !line.starts_with("+abc"))
            .take_while(|line| !line.is_empty())
            .collect();
        assert!(fragments.len() > 1);
        assert_eq!(fragments.concat(), format!("+{text}"));
    }

    #[test]
    fn snapshot_diff_uses_current_theme_colors() {
        let state = diff_state("before\n", "after\n");
        let mut palette = Palette {
            caps: TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::TrueColor,
            },
            mode: ThemeMode::Axome,
            folder_tone: None,
        };
        let rich = MarkdownRenderer::plain();
        let axome = render_drawer(&state, &palette, &rich, 60, 16);
        let ax_err = palette.style_err();
        let ax_ok = palette.style_ok();

        palette.set_mode(ThemeMode::Terminal);
        let terminal = render_drawer(&state, &palette, &rich, 60, 16);

        for (change, axome_style, term_color) in [
            ("-before", ax_err, Color::Red),
            ("+after", ax_ok, Color::Green),
        ] {
            let axome_row = axome
                .rows
                .iter()
                .find(|row| line_plain_text(row).contains(change))
                .unwrap();
            let terminal_row = terminal
                .rows
                .iter()
                .find(|row| line_plain_text(row).contains(change))
                .unwrap();
            assert!(axome_row
                .spans
                .iter()
                .any(|s| s.content == change && s.style == axome_style));
            assert!(terminal_row
                .spans
                .iter()
                .any(|s| s.content == change && s.style.fg == Some(term_color)));
            assert_eq!(line_plain_text(axome_row), line_plain_text(terminal_row));
        }
    }
}
