//! Inline transcript cards (file changes, ask questions, plan review) and
//! shared transcript formatting helpers.

use axome_protocol::{
    chat::{
        ChatAskBlock, ChatCommandExit, ChatDeliverable, ChatQuestions, ChatReview, ChatServiceTier,
    },
    file_diff::GitStatus,
    share::{format_bytes, ArtifactAuditSeverity, ArtifactCsp, ChatArtifactApproval},
};
use ratatui::text::{Line, Span};

use crate::markdown::MarkdownRenderer;
use crate::state::{
    change_display_path, tier_label, ArtifactApprovalDraft, AskDraft, ClickTarget, ReviewDraft,
    ReviewField, TranscriptAction,
};
use crate::theme::{join_spans, wrap_line, wrap_text, Palette};

const MAX_INLINE_CHANGED_FILES: usize = 20;
const MAX_INLINE_AUDIT_FINDINGS: usize = 5;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_changes_card(
    group_id: &str,
    files: &[axome_protocol::chat::ChatFileChange],
    folder: &str,
    session_id: Option<&str>,
    expanded: bool,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
    click_targets: &mut Vec<ClickTarget>,
) {
    let mut adds = 0usize;
    let mut dels = 0usize;
    let mut has_unknown = false;
    let mut unfinished = 0usize;
    for f in files {
        if f.unfinished {
            unfinished += 1;
        }
        match (f.additions, f.deletions) {
            (Some(a), Some(d)) => {
                adds += a;
                dels += d;
            }
            _ => has_unknown = true,
        }
    }

    let header_line = out.len();
    let caret = if expanded {
        palette.accent_soft("▾")
    } else {
        palette.dim("▸")
    };
    let mut header = vec![
        Span::raw("  "),
        caret,
        palette.dim(format!(
            " {} file{} changed",
            files.len(),
            if files.len() == 1 { "" } else { "s" }
        )),
    ];
    if adds > 0 || dels > 0 || has_unknown {
        header.push(palette.muted(" · "));
        let mut need_space = false;
        if adds > 0 {
            header.push(palette.ok(format!("+{adds}")));
            need_space = true;
        }
        if dels > 0 {
            if need_space {
                header.push(Span::raw(" "));
            }
            header.push(palette.err(format!("-{dels}")));
            need_space = true;
        }
        if has_unknown {
            if need_space {
                header.push(Span::raw(" "));
            }
            header.push(palette.muted("…"));
        }
    }
    if unfinished > 0 {
        header.push(palette.muted(" · "));
        header.push(palette.warn(format!("{unfinished} unfinished")));
    }
    if expanded {
        header.push(palette.muted(" · click file to diff"));
    }
    out.push(Line::from(header));
    click_targets.push(ClickTarget {
        line_start: header_line,
        line_end: out.len(),
        action: TranscriptAction::ToggleChanges(group_id.to_owned()),
    });

    if !expanded {
        return;
    }

    for f in files.iter().take(MAX_INLINE_CHANGED_FILES) {
        let row_start = out.len();
        let code = match f.status {
            GitStatus::Added => palette.ok("A"),
            GitStatus::Deleted => palette.err("D"),
            _ => palette.warn("M"),
        };
        let display = change_display_path(f, folder, session_id);
        let mut spans = vec![Span::raw("    "), code, Span::raw(format!("  {display}"))];

        if let (Some(a), Some(d)) = (f.additions, f.deletions) {
            if a > 0 || d > 0 {
                spans.push(Span::raw("  "));
                if a > 0 {
                    spans.push(palette.ok(format!("+{a}")));
                    if d > 0 {
                        spans.push(Span::raw(" "));
                    }
                }
                if d > 0 {
                    spans.push(palette.err(format!("-{d}")));
                }
            }
        }

        let mut flags = Vec::new();
        if f.observed {
            flags.push("cmd");
        }
        if f.unfinished {
            flags.push("unfinished");
        }
        if f.binary {
            flags.push("binary");
        } else if f.omitted {
            flags.push(">4 MiB");
        } else if (f.status != GitStatus::Added && f.before.is_none())
            || (f.status != GitStatus::Deleted && f.after.is_none())
        {
            flags.push("no diff");
        }
        if !flags.is_empty() {
            spans.push(palette.muted(format!("  {}", flags.join(" · "))));
        }

        out.extend(wrap_line(Line::from(spans), w.saturating_sub(2)));
        click_targets.push(ClickTarget {
            line_start: row_start,
            line_end: out.len(),
            action: TranscriptAction::OpenChangeDiff {
                group_id: group_id.to_owned(),
                key: f.key.clone(),
            },
        });
    }

    if files.len() > MAX_INLINE_CHANGED_FILES {
        let more_start = out.len();
        out.push(Line::from(vec![
            Span::raw("    "),
            palette.muted(format!(
                "… +{} more in Files (Ctrl+D)",
                files.len() - MAX_INLINE_CHANGED_FILES
            )),
        ]));
        click_targets.push(ClickTarget {
            line_start: more_start,
            line_end: out.len(),
            action: TranscriptAction::OpenChangesDrawer,
        });
    }
}

pub(super) fn render_ask_card(
    questions: &ChatQuestions,
    draft: &AskDraft,
    focused: bool,
    palette: &Palette,
    rich: &MarkdownRenderer,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let border = if focused {
        palette.border_focus("╭─ Question ")
    } else {
        palette.border("╭─ Question ")
    };
    out.push(Line::from(vec![
        Span::raw("  "),
        border,
        palette.muted(
            "(Alt+A focus · Enter pick/next · Space toggle · Alt+Enter send · Alt+D dismiss)",
        ),
    ]));

    let mut q_idx = 0usize;
    for block in &questions.blocks {
        match block {
            ChatAskBlock::Markdown { text } => {
                rich.append(text, w.saturating_sub(4), 4, out);
            }
            ChatAskBlock::Choice {
                id,
                question,
                options,
                multi,
                ..
            } => {
                let is_active = focused && q_idx == draft.active_question;
                let ans = draft.answers.get(id);
                let title_prefix = if is_active {
                    palette.accent("▸")
                } else {
                    Span::raw(" ")
                };
                let mut hdr = vec![
                    Span::raw("  │ "),
                    title_prefix,
                    Span::raw(" "),
                    palette.accent_soft(question.as_str()),
                ];
                if *multi {
                    hdr.push(Span::raw(" "));
                    hdr.push(palette.muted("(multi)"));
                }
                out.push(Line::from(hdr));
                if ans.is_some_and(|a| a.answered) && !is_active {
                    let chosen = ans.map(|a| a.selected.join(", ")).unwrap_or_default();
                    out.push(Line::from(vec![
                        Span::raw("  │     "),
                        palette.ok(format!("✓ {chosen}")),
                    ]));
                } else {
                    for (opt_i, opt) in options.iter().enumerate() {
                        let picked = ans.is_some_and(|a| a.selected.contains(&opt.value));
                        let cursor = is_active && draft.option_cursor == opt_i;
                        let box_mark = if *multi {
                            if picked {
                                "[x]"
                            } else {
                                "[ ]"
                            }
                        } else if picked {
                            "(●)"
                        } else {
                            "( )"
                        };
                        let rec = if opt.recommended { " ★" } else { "" };
                        let row = format!("    {box_mark} {}{rec}", opt.label);
                        if cursor {
                            let mut spans = vec![Span::raw("  │ ")];
                            spans.extend(
                                palette
                                    .selected_line(Line::from(row), w.saturating_sub(6))
                                    .spans,
                            );
                            out.push(Line::from(spans));
                        } else {
                            out.push(Line::from(format!("  │ {row}")));
                        }
                        if let Some(desc) = opt.description.as_deref() {
                            out.push(Line::from(vec![
                                Span::raw("  │       "),
                                palette.muted(desc),
                            ]));
                        }
                    }
                }
                q_idx += 1;
            }
            ChatAskBlock::Text {
                id,
                question,
                placeholder,
                ..
            } => {
                let placeholder = placeholder.as_deref().unwrap_or("type answer…");
                let is_active = focused && q_idx == draft.active_question;
                push_ask_input(draft, id, question, placeholder, is_active, palette, out);
                q_idx += 1;
            }
            ChatAskBlock::Number { id, question, .. } => {
                let is_active = focused && q_idx == draft.active_question;
                push_ask_input(
                    draft,
                    id,
                    question,
                    "enter number…",
                    is_active,
                    palette,
                    out,
                );
                q_idx += 1;
            }
        }
    }

    // `q_idx` now counts the question blocks rendered above.
    let mut send_spans = vec![Span::raw("  │ ")];
    if focused && draft.active_question >= q_idx {
        send_spans.extend(
            palette
                .selected_line(Line::from("  [ Send answers ]  (Enter)"), 30)
                .spans,
        );
    } else {
        send_spans.push(palette.ok("  [ Send answers ] (Alt+Enter)"));
    }
    out.push(Line::from(send_spans));
    out.push(Line::from(vec![
        Span::raw("  "),
        palette.border("╰────────────────────────────────────"),
    ]));
}

/// Question title plus one `> answer` row (placeholder when empty) for a
/// text or number ask block.
fn push_ask_input(
    draft: &AskDraft,
    id: &str,
    question: &str,
    placeholder: &str,
    is_active: bool,
    palette: &Palette,
    out: &mut Vec<Line<'static>>,
) {
    let text = draft.answers.get(id).map(|a| a.text.as_str()).unwrap_or("");
    let shown = if text.is_empty() {
        palette.muted(placeholder)
    } else {
        Span::raw(text.to_owned())
    };
    let prefix = if is_active {
        palette.accent("▸")
    } else {
        Span::raw(" ")
    };
    out.push(Line::from(vec![
        Span::raw("  │ "),
        prefix,
        Span::raw(" "),
        palette.accent_soft(question.to_owned()),
    ]));
    out.push(Line::from(vec![
        Span::raw("  │     > "),
        shown,
        Span::raw(if is_active { "█" } else { "" }),
    ]));
}

pub(super) fn render_review_card(
    review: &ChatReview,
    draft: &ReviewDraft,
    focused: bool,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let title = if review.plan {
        format!("Plan ready for review ({})", review.mode)
    } else {
        format!("Mode result ready for review ({})", review.mode)
    };
    let border = if focused {
        palette.border_focus(format!("╭─ {title} "))
    } else {
        palette.border(format!("╭─ {title} "))
    };
    out.push(Line::from(vec![
        Span::raw("  "),
        border,
        palette.muted("(Alt+R focus · ←/→ action · Enter run)"),
    ]));

    if review.plan {
        let save_label = if draft.editing_field == Some(ReviewField::SaveAs) {
            format!("Save as: {}█", draft.save_as)
        } else {
            format!(
                "Save as: {}  (press 's' to edit, 'e' for $EDITOR)",
                draft.save_as
            )
        };
        out.push(Line::from(vec![Span::raw("  │ "), palette.dim(save_label)]));
    } else {
        let preview = serde_json::to_string_pretty(&review.result).unwrap_or_default();
        for line in preview.lines().take(6) {
            for wrapped in wrap_text(line, w.saturating_sub(6)) {
                out.push(Line::from(vec![Span::raw("  │ "), palette.dim(wrapped)]));
            }
        }
    }

    let fb_label = if draft.editing_field == Some(ReviewField::Feedback) {
        format!("Feedback: {}█", draft.feedback)
    } else if !draft.feedback.is_empty() {
        format!("Feedback: {}", draft.feedback)
    } else {
        "Feedback: (press 'f' to type revision feedback)".to_owned()
    };
    out.push(Line::from(vec![Span::raw("  │ "), palette.dim(fb_label)]));

    let rendered_actions: Vec<Span<'static>> = draft
        .actions()
        .iter()
        .enumerate()
        .map(|(i, action)| {
            let label = action.label();
            if focused && i == draft.selected_action {
                palette.user_badge(format!(" {label} "))
            } else {
                palette.chip(format!(" {label} "))
            }
        })
        .collect();
    let mut act_spans = vec![Span::raw("  │ ")];
    act_spans.extend(join_spans(rendered_actions, Span::raw(" ")).spans);
    out.push(Line::from(act_spans));
    out.push(Line::from(vec![
        Span::raw("  "),
        palette.border("╰────────────────────────────────────"),
    ]));
}

pub(super) fn render_artifact_card(
    approval: &ChatArtifactApproval,
    draft: &ArtifactApprovalDraft,
    focused: bool,
    palette: &Palette,
    w: usize,
    out: &mut Vec<Line<'static>>,
) {
    let title = format!("Publish {} · v{} ", approval.title, approval.next_version);
    let border = if focused {
        palette.border_focus(format!("╭─ {title}"))
    } else {
        palette.border(format!("╭─ {title}"))
    };
    out.push(Line::from(vec![Span::raw("  "), border]));

    let file_count = approval.files.len();
    let file_word = if file_count == 1 { "file" } else { "files" };
    let mut target = format!(
        "{} ({}) · {file_count} {file_word} · {}",
        approval.host_name,
        approval.base_domain,
        format_bytes(approval.total_bytes),
    );
    if let Some(id) = approval.existing_id.as_deref() {
        target.push_str(&format!(" · update {id}"));
    }
    for wrapped in wrap_text(&target, w.saturating_sub(6)) {
        out.push(Line::from(vec![Span::raw("  │ "), palette.dim(wrapped)]));
    }

    let has_external_csp = !matches!(approval.csp, ArtifactCsp::SelfContained);
    let is_clean = !approval.audit.has_escalation
        && approval.audit.findings.is_empty()
        && approval.audit.scrubbed_paths == 0
        && !has_external_csp;

    if is_clean {
        out.push(Line::from(vec![
            Span::raw("  │ "),
            palette.ok("Audit: clean"),
        ]));
    } else {
        if approval.audit.has_escalation {
            let reasons = if approval.audit.escalation_reasons.is_empty() {
                "escalation flagged".to_owned()
            } else {
                approval.audit.escalation_reasons.join("; ")
            };
            for wrapped in wrap_text(&format!("! Audit: {reasons}"), w.saturating_sub(6)) {
                out.push(Line::from(vec![Span::raw("  │ "), palette.warn(wrapped)]));
            }
        }

        if !approval.audit.findings.is_empty() {
            for finding in approval
                .audit
                .findings
                .iter()
                .take(MAX_INLINE_AUDIT_FINDINGS)
            {
                let text = format!(
                    "  [{}] {}: {} ({})",
                    finding.kind,
                    finding.path,
                    finding.detail,
                    match finding.severity {
                        ArtifactAuditSeverity::Block => "block",
                        ArtifactAuditSeverity::Warning => "warn",
                    }
                );
                let style = |s: String| match finding.severity {
                    ArtifactAuditSeverity::Block => palette.err(s),
                    ArtifactAuditSeverity::Warning => palette.warn(s),
                };
                for wrapped in wrap_text(&text, w.saturating_sub(6)) {
                    out.push(Line::from(vec![Span::raw("  │ "), style(wrapped)]));
                }
            }
            if approval.audit.findings.len() > MAX_INLINE_AUDIT_FINDINGS {
                let more = approval.audit.findings.len() - MAX_INLINE_AUDIT_FINDINGS;
                out.push(Line::from(vec![
                    Span::raw("  │ "),
                    palette.muted(format!("  … +{more} more")),
                ]));
            }
        }

        if let ArtifactCsp::External {
            connect_src,
            img_src,
            script_src,
        } = &approval.csp
        {
            let mut origins = Vec::new();
            if !connect_src.is_empty() {
                origins.push(format!("connect-src {}", connect_src.join(", ")));
            }
            if !img_src.is_empty() {
                origins.push(format!("img-src {}", img_src.join(", ")));
            }
            if !script_src.is_empty() {
                origins.push(format!("script-src {}", script_src.join(", ")));
            }
            let text = if origins.is_empty() {
                "CSP: external".to_owned()
            } else {
                format!("CSP: {}", origins.join(" · "))
            };
            for wrapped in wrap_text(&text, w.saturating_sub(6)) {
                out.push(Line::from(vec![Span::raw("  │ "), palette.dim(wrapped)]));
            }
        }

        if approval.audit.scrubbed_paths > 0 {
            let n = approval.audit.scrubbed_paths;
            let word = if n == 1 { "path" } else { "paths" };
            out.push(Line::from(vec![
                Span::raw("  │ "),
                palette.dim(format!("Scrubbed: {n} local {word}")),
            ]));
        }
    }

    if approval.allow_auto_approve {
        let mark = if draft.auto_approve { "x" } else { " " };
        out.push(Line::from(vec![
            Span::raw("  │ "),
            palette.dim(format!("Auto-approve: [{mark}]")),
        ]));
    }

    if approval.existing_id.is_none() {
        let slug_line = if draft.editing_slug {
            format!("Slug: {}█", draft.custom_slug)
        } else if !draft.custom_slug.is_empty() {
            format!("Slug: {}", draft.custom_slug)
        } else {
            format!(
                "Slug: (random: {} · press 's' to edit)",
                approval.suggested_random_id
            )
        };
        out.push(Line::from(vec![Span::raw("  │ "), palette.dim(slug_line)]));
    }

    let expiry_spans: Vec<Span<'static>> = ArtifactApprovalDraft::EXPIRIES
        .iter()
        .map(|expiry| {
            let label = ArtifactApprovalDraft::expiry_label(*expiry);
            if *expiry == draft.expiry {
                if focused {
                    palette.user_badge(format!(" {label} "))
                } else {
                    palette.accent_soft(format!("[{label}]"))
                }
            } else {
                palette.muted(format!(" {label} "))
            }
        })
        .collect();
    let mut row = vec![Span::raw("  │ "), palette.dim("Expires: ")];
    row.extend(join_spans(expiry_spans, Span::raw(" ")).spans);
    out.push(Line::from(row));

    let hint = if draft.editing_slug {
        "(Enter/Esc done editing slug · Ctrl+U clear)".to_owned()
    } else {
        let mut parts = vec!["Alt+P focus", "Enter approve"];
        if approval.allow_auto_approve {
            parts.push("Space auto-approve");
        }
        parts.push("Tab expiry");
        if approval.existing_id.is_none() {
            parts.push("s slug");
        }
        parts.push("Alt+D decline");
        format!("({})", parts.join(" · "))
    };
    for wrapped in wrap_text(&hint, w.saturating_sub(6)) {
        out.push(Line::from(vec![Span::raw("  │ "), palette.muted(wrapped)]));
    }

    out.push(Line::from(vec![
        Span::raw("  "),
        palette.border("╰────────────────────────────────────"),
    ]));
}

pub(super) fn format_answer_footer(
    persona: Option<&str>,
    mode: Option<&str>,
    model: &str,
    effort: &str,
    tier: ChatServiceTier,
    prev: Option<&(Option<String>, Option<String>, String, String)>,
    palette: &Palette,
) -> Line<'static> {
    let mut segs: Vec<Span<'static>> = Vec::new();
    let p_changed = prev.is_some_and(|p| p.0.as_deref() != persona);
    if persona.is_some() || p_changed {
        let text = persona.unwrap_or("Default");
        segs.push(if p_changed {
            palette.accent_soft(text)
        } else {
            palette.dim(text)
        });
    }
    let m_changed = prev.is_some_and(|p| p.1.as_deref() != mode);
    if let Some(m) = mode {
        segs.push(if m_changed {
            palette.warn(m)
        } else {
            palette.dim(m)
        });
    }
    let mod_changed = prev.is_some_and(|p| p.2 != model);
    segs.push(if mod_changed {
        palette.accent_soft(model)
    } else {
        palette.muted(model)
    });
    if effort != "off" {
        let e_changed = prev.is_some_and(|p| p.3 != effort);
        segs.push(if e_changed {
            palette.accent_soft(effort)
        } else {
            palette.muted(effort)
        });
    }
    if tier != ChatServiceTier::Standard {
        segs.push(palette.warn(tier_label(tier)));
    }
    join_spans(segs, palette.muted(" · "))
}

pub fn summarize_tool_call(name: &str, args: &serde_json::Value) -> String {
    let pick_str = |k: &str| args.get(k).and_then(|v| v.as_str());
    match name {
        "read" => {
            if let Some(p) = pick_str("path") {
                format!("Read {p}")
            } else {
                "Read file".to_owned()
            }
        }
        "edit" => {
            if let Some(p) = pick_str("path") {
                format!("Edit {p}")
            } else {
                "Edit file".to_owned()
            }
        }
        "write" => {
            if let Some(p) = pick_str("path") {
                format!("Write {p}")
            } else {
                "Write file".to_owned()
            }
        }
        "bash" => {
            if let Some(cmd) = pick_str("command") {
                format!("Ran {}", first_line_preview(cmd, 64))
            } else {
                "Ran command".to_owned()
            }
        }
        "grep" => {
            let pat = pick_str("pattern").unwrap_or("");
            format!("Grep {}", first_line_preview(pat, 48))
        }
        "find" => {
            let pat = pick_str("pattern")
                .or_else(|| pick_str("glob"))
                .unwrap_or("");
            format!("Find {}", first_line_preview(pat, 48))
        }
        "codemode" => {
            let label = pick_str("label").unwrap_or("script");
            format!("Codemode: {label}")
        }
        "call" => {
            let target = pick_str("tool")
                .or_else(|| pick_str("name"))
                .unwrap_or("tool");
            format!("Call {target}")
        }
        _ => {
            if let Some(p) = pick_str("path")
                .or_else(|| pick_str("query"))
                .or_else(|| pick_str("url"))
            {
                format!("{name} {}", first_line_preview(p, 56))
            } else {
                name.to_owned()
            }
        }
    }
}

pub(super) fn tool_result_extra(
    name: &str,
    details: Option<&serde_json::Value>,
    deliverables: &[ChatDeliverable],
) -> String {
    let mut parts = Vec::new();
    if name == "bash" {
        if let Some(files) = details
            .and_then(|d| d.get("files"))
            .and_then(|f| f.as_array())
        {
            if !files.is_empty() {
                parts.push(format!("{} files changed", files.len()));
            }
        }
    }
    // A reviewed mode `yield`, direct or through `call`, submits its result and ends the turn.
    if let Some(mode) = details
        .filter(|d| d.get("outcome").and_then(|o| o.as_str()) == Some("submitted"))
        .and_then(|d| d.get("mode"))
        .and_then(|m| m.as_str())
    {
        parts.push(format!("{mode} result"));
    }
    if !deliverables.is_empty() {
        parts.push(format!("{} deliverable(s)", deliverables.len()));
    }
    parts.join(" · ")
}

pub(super) fn format_exit(exit: Option<&ChatCommandExit>) -> String {
    match exit {
        Some(ChatCommandExit::Exited { code }) => format!(" exit {code}"),
        Some(ChatCommandExit::Signaled { signal }) => format!(" sig {signal}"),
        Some(ChatCommandExit::TimedOut { after_secs }) => format!(" timeout {after_secs:.0}s"),
        Some(ChatCommandExit::Killed { .. }) => " killed".into(),
        Some(ChatCommandExit::Aborted) => " aborted".into(),
        Some(ChatCommandExit::Interrupted) => " interrupted".into(),
        None => String::new(),
    }
}

pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{}s", ms / 1000)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn first_line_preview(s: &str, max_chars: usize) -> String {
    let first = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if first.chars().count() <= max_chars {
        first.to_owned()
    } else {
        let mut cut: String = first.chars().take(max_chars.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }
}
