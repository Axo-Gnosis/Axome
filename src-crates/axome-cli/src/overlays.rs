//! Modal overlays rendered on sleek elevated surfaces:
//! - Pi / OMP-style Session Tree (`Ctrl+T`)
//! - Tabbed Settings & Model Roles (`Ctrl+,`)
//! - Models, Roles, Personas, Effort & Tier picker (`Ctrl+M`)
//! - Sessions switcher (`Ctrl+S`)
//! - Providers, OAuth Login & Subscription Usage (`Ctrl+L`)
//! - Nix environment & Git worktrees
//! - Categorized Command Palette (`Ctrl+P`) and Help (`F1`)

use std::collections::HashSet;

use axome_protocol::{
    axo::{AxoCredentialSource, AxoLoginQuestionKind, AxoLoginStatus, AxoProviderStatus},
    chat::{ChatAgentRunAs, ChatModel, ChatServiceTier, ChatThinking},
    session::IndexedSession,
};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use ratatui::Frame;

use crate::composer::fuzzy_score;
use crate::settings_view::{render_settings_content, SettingsModal, STANDARD_ROLES};
use crate::state::{thinking_label, tier_label, AppState};
use crate::theme::{
    join_left_right, join_spans, pad_line, truncate_line, truncate_str, wrap_line, wrap_text,
    Palette, Surface,
};
use crate::tree::{render_bottom_tree_sheet, SessionTree, TreeFilter, TreeRow};

/// Active modal overlay rendered as a full-width bottom-anchored sheet.
#[derive(Debug, Clone)]
pub enum Overlay {
    Tree {
        tree: SessionTree,
        filter: TreeFilter,
        query: String,
        selected: usize,
    },
    Settings(Box<SettingsModal>),
    Sessions {
        query: String,
        selected: usize,
        all_projects: bool,
        cross_project_sessions: Vec<(String, IndexedSession)>,
    },
    Models {
        /// 0 = Roles, 1 = Models, 2 = Personas, 3 = Tiers
        tab: usize,
        query: String,
        selected: usize,
        effort_idx: usize,
    },
    Providers {
        selected: usize,
        login: Option<Box<ActiveLogin>>,
        key_prompt: Option<KeyPrompt>,
    },
    Nix {
        selected: usize,
    },
    Worktrees {
        selected: usize,
        new_branch: Option<String>,
    },
    Palette {
        query: String,
        selected: usize,
    },
    RenameTitle {
        input: String,
    },
    Help,
}

#[derive(Debug, Clone)]
pub struct ActiveLogin {
    pub provider: String,
    pub login_id: String,
    pub status: AxoLoginStatus,
    pub answer_input: String,
    pub option_idx: usize,
}

#[derive(Debug, Clone)]
pub struct KeyPrompt {
    pub provider: String,
    pub input: String,
}

/// Palette action identifiers dispatched by [`crate::app`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAction {
    OpenTree,
    OpenSettings,
    OpenSessions,
    NewSession,
    OpenModels,
    OpenRoles,
    OpenProviders,
    OpenNix,
    OpenWorktrees,
    ToggleDrawer,
    OpenDrawerPlan,
    OpenDrawerFiles,
    OpenDrawerAgents,
    OpenDrawerJobs,
    OpenDrawerSession,
    OpenDrawerToolbox,
    OpenDrawerMemory,
    OpenDrawerExtensions,
    CycleFold,
    ToggleTheme,
    CycleEffort,
    Compact,
    RegenerateTitle,
    RenameTitle,
    ForkLatest,
    OpenEditor,
    RefreshUsage,
    Help,
    Quit,
}

pub const PALETTE_ENTRIES: &[(&str, &str, &str, PaletteAction)] = &[
    // Navigation & Sessions
    (
        "Session",
        "Session Tree (branches & navigate)",
        "Esc Esc / Ctrl+T",
        PaletteAction::OpenTree,
    ),
    (
        "Session",
        "Switch / Resume Sessions",
        "/resume / Ctrl+S",
        PaletteAction::OpenSessions,
    ),
    (
        "Session",
        "New Chat Session",
        "Ctrl+N",
        PaletteAction::NewSession,
    ),
    (
        "Session",
        "Fork from Latest User Turn",
        "",
        PaletteAction::ForkLatest,
    ),
    (
        "Session",
        "Rename Chat Title",
        "",
        PaletteAction::RenameTitle,
    ),
    (
        "Session",
        "Regenerate Chat Title & Icon",
        "",
        PaletteAction::RegenerateTitle,
    ),
    (
        "Session",
        "Compact Session Context",
        "/compact",
        PaletteAction::Compact,
    ),
    // Configuration
    (
        "Config",
        "Settings (Models, Roles, Tools, Memory)",
        "Ctrl+,",
        PaletteAction::OpenSettings,
    ),
    (
        "Config",
        "Pick Model / Effort / Tier / Persona",
        "",
        PaletteAction::OpenModels,
    ),
    (
        "Config",
        "Pick Model Role (@default, @reason, …)",
        "Ctrl+M",
        PaletteAction::OpenRoles,
    ),
    (
        "Config",
        "Providers, API Keys & OAuth Login",
        "Ctrl+L",
        PaletteAction::OpenProviders,
    ),
    (
        "Config",
        "Refresh Subscription Usage",
        "",
        PaletteAction::RefreshUsage,
    ),
    (
        "Config",
        "Cycle Reasoning Effort",
        "Alt+T",
        PaletteAction::CycleEffort,
    ),
    // Inspector Panels
    (
        "Panel",
        "Toggle Right Inspector Drawer",
        "Ctrl+D",
        PaletteAction::ToggleDrawer,
    ),
    (
        "Panel",
        "Inspector: Plan Review",
        "",
        PaletteAction::OpenDrawerPlan,
    ),
    (
        "Panel",
        "Inspector: Session Changes & Diffs",
        "",
        PaletteAction::OpenDrawerFiles,
    ),
    (
        "Panel",
        "Inspector: Subagents & Teams",
        "",
        PaletteAction::OpenDrawerAgents,
    ),
    (
        "Panel",
        "Inspector: Background Jobs",
        "",
        PaletteAction::OpenDrawerJobs,
    ),
    (
        "Panel",
        "Inspector: Session, Context & Usage",
        "",
        PaletteAction::OpenDrawerSession,
    ),
    (
        "Panel",
        "Inspector: Toolbox (Tools/Skills/Modes)",
        "",
        PaletteAction::OpenDrawerToolbox,
    ),
    (
        "Panel",
        "Inspector: Long-Term Memory",
        "",
        PaletteAction::OpenDrawerMemory,
    ),
    (
        "Panel",
        "Inspector: Extensions",
        "Ctrl+E",
        PaletteAction::OpenDrawerExtensions,
    ),
    // Project & Workspace
    (
        "Project",
        "Nix Environment (detect / evaluate)",
        "",
        PaletteAction::OpenNix,
    ),
    (
        "Project",
        "Git Worktrees (list / create / switch)",
        "",
        PaletteAction::OpenWorktrees,
    ),
    (
        "View",
        "Toggle Theme (Axome / Terminal)",
        "/theme",
        PaletteAction::ToggleTheme,
    ),
    (
        "View",
        "Cycle Transcript Fold Level",
        "Alt+O",
        PaletteAction::CycleFold,
    ),
    (
        "View",
        "Edit Draft in $EDITOR",
        "Alt+G",
        PaletteAction::OpenEditor,
    ),
    (
        "View",
        "Keyboard Shortcuts & Help",
        "F1",
        PaletteAction::Help,
    ),
    ("App", "Quit Axome CLI", "Ctrl+Q", PaletteAction::Quit),
];

/// Resolves all configured + standard model roles for the current folder.
pub fn resolve_model_roles(state: &AppState) -> Vec<(String, Option<String>, String)> {
    let settings_roles = state.settings.as_ref().map(|s| &s.settings.axo.model_roles);
    let catalog_roles = state
        .catalog
        .as_ref()
        .map(|c| c.roles.as_slice())
        .unwrap_or(&[]);

    let mut out = Vec::new();
    for (name, desc) in STANDARD_ROLES {
        let model = settings_roles
            .and_then(|m| m.get(*name).cloned())
            .or_else(|| {
                catalog_roles
                    .iter()
                    .find(|r| r.name == *name)
                    .and_then(|r| r.model.clone())
            });
        out.push(((*name).to_owned(), model, (*desc).to_owned()));
    }
    if let Some(map) = settings_roles {
        for (name, model) in map {
            if !out.iter().any(|(n, _, _)| n == name) {
                out.push((
                    name.clone(),
                    Some(model.clone()),
                    "Custom model role".into(),
                ));
            }
        }
    }
    for r in catalog_roles {
        if !out.iter().any(|(n, _, _)| n == &r.name) {
            out.push((r.name.clone(), r.model.clone(), "Configured role".into()));
        }
    }
    out
}

pub(crate) enum ModelChoice<'a> {
    Role(String, Option<String>, String),
    Model(&'a ChatModel),
    Persona(Option<&'a str>, &'a str),
    Tier(ChatServiceTier, &'static str),
}

pub(crate) fn model_choices<'a>(
    state: &'a AppState,
    tab: usize,
    query: &str,
) -> Vec<ModelChoice<'a>> {
    match tab {
        0 => {
            let q = query.to_lowercase();
            resolve_model_roles(state)
                .into_iter()
                .filter(|(name, model, desc)| {
                    q.is_empty()
                        || fuzzy_score(
                            &format!("{name} {} {desc}", model.as_deref().unwrap_or("")),
                            &q,
                        )
                        .is_some()
                })
                .map(|(name, model, desc)| ModelChoice::Role(name, model, desc))
                .collect()
        }
        1 => {
            let q = query.to_lowercase();
            state
                .catalog
                .iter()
                .flat_map(|cat| &cat.models)
                .filter(|m| {
                    q.is_empty() || fuzzy_score(&format!("{} {}", m.selector, m.name), &q).is_some()
                })
                .map(ModelChoice::Model)
                .collect()
        }
        2 => std::iter::once(ModelChoice::Persona(None, "built-in harness"))
            .chain(
                state
                    .chat
                    .iter()
                    .flat_map(|chat| &chat.toolbox.agents)
                    .filter(|a| {
                        matches!(a.run_as, Some(ChatAgentRunAs::Root | ChatAgentRunAs::Any))
                    })
                    .map(|a| ModelChoice::Persona(Some(&a.name), &a.description)),
            )
            .collect(),
        _ => [
            ModelChoice::Tier(
                ChatServiceTier::Standard,
                "Standard — default pricing & speed",
            ),
            ModelChoice::Tier(ChatServiceTier::Flex, "Flex — lower cost, relaxed latency"),
            ModelChoice::Tier(ChatServiceTier::Fast, "Fast — priority throughput"),
            ModelChoice::Tier(
                ChatServiceTier::Ultrafast,
                "Ultrafast — lowest latency where supported",
            ),
        ]
        .into(),
    }
}

pub(crate) fn bounded_model_index(index: usize, len: usize) -> usize {
    index.min(len.saturating_sub(1))
}

pub(crate) fn model_choice_at(
    mut choices: Vec<ModelChoice<'_>>,
    selected: usize,
) -> Option<ModelChoice<'_>> {
    (!choices.is_empty()).then(|| {
        let index = bounded_model_index(selected, choices.len());
        choices.swap_remove(index)
    })
}

pub(crate) fn model_effort(model: &ChatModel, index: usize) -> Option<ChatThinking> {
    model
        .thinking
        .get(bounded_model_index(index, model.thinking.len()))
        .copied()
}

/// Flattens the tree inside `Overlay::Tree` using current active branch IDs.
pub fn visible_tree_rows(
    tree: &SessionTree,
    state: &AppState,
    filter: TreeFilter,
    query: &str,
) -> Vec<TreeRow> {
    let active_ids: HashSet<String> = state
        .chat
        .as_ref()
        .map(|c| c.entries.iter().map(|e| e.id.clone()).collect())
        .unwrap_or_default();
    let active_leaf = state
        .chat
        .as_ref()
        .and_then(|c| c.entries.last())
        .map(|e| e.id.as_str());
    tree.flatten(&active_ids, active_leaf, filter, query)
}

/// Filters sessions using desktop Axome's search operators (`is:pinned`, `is:archived`).
pub fn filter_sessions<'a>(
    state: &'a AppState,
    cross: Option<&'a [(String, IndexedSession)]>,
    query: &str,
) -> Vec<(&'a str, &'a IndexedSession)> {
    let mut only_pinned = false;
    let mut only_archived = false;
    let mut terms = Vec::new();
    for tok in query.split_whitespace() {
        match tok.to_lowercase().as_str() {
            "is:pinned" => only_pinned = true,
            "is:archived" => only_archived = true,
            _ => terms.push(tok.to_lowercase()),
        }
    }
    let mut out: Vec<_> = match cross {
        Some(rows) => rows
            .iter()
            .map(|(folder, s)| (folder.as_str(), s))
            .collect(),
        None => state
            .sessions
            .iter()
            .flat_map(|index| &index.sessions)
            .map(|s| (state.folder.as_str(), s))
            .collect(),
    };
    out.retain(|(folder, s)| {
        if only_pinned && !s.pinned {
            return false;
        }
        if only_archived {
            if !s.archived {
                return false;
            }
        } else if s.archived && terms.is_empty() {
            return false;
        }
        if terms.is_empty() {
            return true;
        }
        let hay = format!(
            "{} {} {} {}",
            s.title.as_deref().unwrap_or(""),
            s.last_message
                .as_ref()
                .map(|m| m.text.as_str())
                .unwrap_or(""),
            s.session_id,
            folder
        );
        terms.iter().all(|t| fuzzy_score(&hay, t).is_some())
    });
    out.sort_by(|a, b| {
        b.1.pinned
            .cmp(&a.1.pinned)
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
    });
    out
}

/// Renders the active overlay as a full-width bottom-anchored sheet into a
/// Ratatui [`Frame`], clearing only the sheet region right above the status bar.
pub fn render_overlay(
    frame: &mut Frame<'_>,
    overlay: &Overlay,
    state: &AppState,
    palette: &Palette,
) {
    let area = frame.area();
    let Some((top, lines)) = render_overlay_sheet(overlay, state, palette, area.width, area.height)
    else {
        return;
    };
    let bottom_row_exclusive = usize::from(area.height).saturating_sub(1);
    let sheet_h = lines.len().min(bottom_row_exclusive.saturating_sub(top));
    if sheet_h == 0 {
        return;
    }
    let sheet_rect = Rect::new(area.x, area.y + top as u16, area.width, sheet_h as u16);
    frame.render_widget(Clear, sheet_rect);
    let buf = frame.buffer_mut();
    for (i, line) in lines.iter().take(sheet_h).enumerate() {
        buf.set_line(
            sheet_rect.x,
            sheet_rect.y + i as u16,
            line,
            sheet_rect.width,
        );
    }
}

/// Builds the active overlay as `(top_row, sheet_lines)` expanding upward
/// right above the bottom status footer (same clean UX as Session Tree,
/// with zero floating dialogs shifting the middle of the screen).
pub fn render_overlay_sheet(
    overlay: &Overlay,
    state: &AppState,
    palette: &Palette,
    width: u16,
    height: u16,
) -> Option<(usize, Vec<Line<'static>>)> {
    let fw = usize::from(width.max(30));
    let fh = if matches!(overlay, Overlay::Models { .. }) {
        usize::from(height)
    } else {
        usize::from(height.max(12))
    };
    let bottom_row_exclusive = fh.saturating_sub(1);

    if let Overlay::Tree {
        tree,
        filter,
        query,
        selected,
    } = overlay
    {
        let rows = visible_tree_rows(tree, state, *filter, query);
        return render_bottom_tree_sheet(
            &rows,
            *selected,
            *filter,
            query,
            palette,
            fw,
            bottom_row_exclusive,
        );
    }

    if bottom_row_exclusive < 6 || fw < 24 {
        return None;
    }
    let max_sheet_h = ((bottom_row_exclusive * 78) / 100)
        .max(7)
        .min(bottom_row_exclusive - 1);
    let inner_w = fw.saturating_sub(4);
    let (title, hint, content) = render_overlay_content(
        overlay,
        state,
        palette,
        inner_w,
        max_sheet_h - SHEET_CHROME_ROWS,
    );
    Some(build_bottom_sheet(
        &title,
        &hint,
        &content,
        palette,
        fw,
        bottom_row_exclusive,
        max_sheet_h,
    ))
}

const SHEET_CHROME_ROWS: usize = 4;

fn build_bottom_sheet(
    title: &str,
    hint: &str,
    content: &[Line<'static>],
    palette: &Palette,
    width: usize,
    bottom_row_exclusive: usize,
    max_sheet_h: usize,
) -> (usize, Vec<Line<'static>>) {
    let sheet_h = (content.len().max(3) + SHEET_CHROME_ROWS).min(max_sheet_h);
    let top = bottom_row_exclusive - sheet_h;
    let body_rows = sheet_h - SHEET_CHROME_ROWS;
    let inner_w = width - 4;
    let rule_ch = if palette.caps.unicode { "─" } else { "-" };

    let mut lines = Vec::with_capacity(sheet_h);
    lines.push(palette.surface_line(
        Line::from(palette.border_focus(rule_ch.repeat(width))),
        Surface::Status,
        width,
    ));
    let header_l = Line::from(vec![
        Span::raw(" "),
        palette.bright(title),
        Span::raw("  "),
        palette.muted(hint),
    ]);
    let header_r = Line::from(vec![palette.muted("esc close"), Span::raw(" ")]);
    lines.push(palette.surface_line(
        join_left_right(header_l, header_r, width),
        Surface::Status,
        width,
    ));
    lines.push(palette.surface_line(palette.divider(width), Surface::Modal, width));

    for row in content.iter().take(body_rows) {
        let mut padded = vec![Span::raw("  ")];
        padded.extend(pad_line(row.clone(), inner_w).spans);
        lines.push(palette.surface_line(Line::from(padded), Surface::Modal, width));
    }
    while lines.len() + 1 < sheet_h {
        lines.push(palette.surface_line(Line::default(), Surface::Modal, width));
    }
    lines.push(palette.surface_line(
        Line::from(palette.border(rule_ch.repeat(width))),
        Surface::Modal,
        width,
    ));

    (top, lines)
}

fn render_overlay_content(
    overlay: &Overlay,
    state: &AppState,
    palette: &Palette,
    w: usize,
    body_height: usize,
) -> (String, String, Vec<Line<'static>>) {
    let mut out: Vec<Line<'static>> = Vec::new();
    match overlay {
        Overlay::Tree { .. } => (String::new(), String::new(), out),

        Overlay::Settings(modal) => render_settings_content(modal, state, palette, w),

        Overlay::Sessions {
            query,
            selected,
            all_projects,
            cross_project_sessions,
        } => {
            let scope = if *all_projects {
                "All Saved Projects"
            } else {
                "Current Folder"
            };
            out.push(Line::from(vec![
                Span::raw(format!("Search: {query}█   ")),
                palette.chip(format!(" {scope} ")),
            ]));
            out.push(palette.divider(w));

            let filtered = filter_sessions(
                state,
                all_projects.then_some(cross_project_sessions.as_slice()),
                query,
            );
            let selected = (*selected).min(filtered.len().saturating_sub(1));
            if filtered.is_empty() {
                out.push(Line::from(
                    palette.dim("No matching sessions. Press Ctrl+N to start a new chat."),
                ));
            } else {
                let start = selected.saturating_sub(10);
                for (i, (folder, s)) in filtered.iter().enumerate().skip(start).take(12) {
                    let pin = if s.pinned { "★ " } else { "" };
                    let arch = if s.archived { "[archived] " } else { "" };
                    let active = if state.session_id() == Some(s.session_id.as_str()) {
                        "● "
                    } else {
                        "  "
                    };
                    let title = s
                        .title
                        .as_deref()
                        .or_else(|| s.last_message.as_ref().map(|m| m.text.as_str()))
                        .unwrap_or("(empty chat)");
                    let folder_tag = if *all_projects {
                        let name = std::path::Path::new(folder)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(folder);
                        format!("[{name}] ")
                    } else {
                        String::new()
                    };
                    let model = s.model.as_deref().unwrap_or("");
                    let row = Line::from(vec![
                        Span::raw(format!(
                            "{active}{pin}{arch}{folder_tag}{}  ",
                            truncate_str(title, w.saturating_sub(26), Some("…"))
                        )),
                        palette.muted(model),
                    ]);
                    if i == selected {
                        out.push(palette.selected_line(row, w));
                    } else {
                        out.push(truncate_line(row, w, Some("…")));
                    }
                }
            }
            (
                "Sessions".into(),
                "Enter open · Tab scope · Alt+P pin · Alt+A archive · Alt+X close · Ctrl+N new"
                    .into(),
                out,
            )
        }

        Overlay::Models {
            tab,
            query,
            selected,
            effort_idx,
        } => {
            let choices = model_choices(state, *tab, query);
            let sel = bounded_model_index(*selected, choices.len());
            let current = state
                .chat
                .as_ref()
                .and_then(|c| c.live.selected.model.as_deref());
            let effort_model = match choices.get(sel) {
                Some(ModelChoice::Model(model))
                    if !model.thinking.is_empty() && body_height >= 3 =>
                {
                    Some(*model)
                }
                _ => None,
            };
            if body_height >= 2 {
                let tab_spans: Vec<Span<'static>> = ["Roles", "Models", "Personas", "Tiers"]
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        if i == *tab {
                            palette.user_badge(format!(" {t} "))
                        } else {
                            palette.muted(format!(" {t} "))
                        }
                    })
                    .collect();
                let mut hdr_spans = join_spans(tab_spans, Span::raw(" ")).spans;
                hdr_spans.push(Span::raw(format!("   Search: {query}█")));
                out.push(Line::from(hdr_spans));
            }
            if body_height >= 3 + usize::from(effort_model.is_some()) {
                out.push(palette.divider(w));
            }
            let choice_rows = body_height - out.len() - usize::from(effort_model.is_some());
            if choices.is_empty() {
                out.push(Line::from(palette.dim(
                    if *tab == 1 && state.catalog.is_none() {
                        "Model catalog loading…"
                    } else {
                        "No matching choices."
                    },
                )));
            }
            let start = sel.saturating_sub(choice_rows.saturating_sub(1));
            for (i, choice) in choices.iter().enumerate().skip(start).take(choice_rows) {
                let row: Line<'static> = match choice {
                    ModelChoice::Role(name, model, desc) => {
                        let pill = palette.role_badge(format!(" @{name:<8} "));
                        let target = model
                            .as_deref()
                            .map(|m| palette.accent_soft(m))
                            .unwrap_or_else(|| palette.muted("(inherits @default)"));
                        let mut spans = vec![pill, Span::raw("  ")];
                        spans.extend(pad_line(Line::from(target), 28).spans);
                        spans.push(Span::raw("  "));
                        spans.push(palette.dim(desc.as_str()));
                        Line::from(spans)
                    }
                    ModelChoice::Model(model) => {
                        let cur = if current == Some(model.selector.as_str()) {
                            "● "
                        } else {
                            "  "
                        };
                        let ctx = format!("{}k", model.context_window / 1000);
                        Line::from(vec![
                            Span::raw(cur),
                            palette.bright(model.selector.as_str()),
                            Span::raw("  "),
                            palette.dim(model.name.as_str()),
                            Span::raw("  "),
                            palette.muted(format!("[{ctx}]")),
                        ])
                    }
                    ModelChoice::Persona(name, desc) => {
                        Line::from(format!("{} - {desc}", name.unwrap_or("Default")))
                    }
                    ModelChoice::Tier(tier, desc) => {
                        Line::from(format!("{:<10}  {desc}", tier_label(*tier)))
                    }
                };
                if i == sel {
                    out.push(palette.selected_line(row, w));
                } else {
                    out.push(truncate_line(row, w, Some("…")));
                }
            }
            if let Some(model) = effort_model {
                let effort = model_effort(model, *effort_idx);
                let levels: Vec<Span<'static>> = model
                    .thinking
                    .iter()
                    .map(|&t| {
                        let label = format!(" {} ", thinking_label(t));
                        if Some(t) == effort {
                            palette.user_badge(label)
                        } else {
                            palette.muted(label)
                        }
                    })
                    .collect();
                let mut eff_spans = vec![Span::raw("Effort (←/→): ")];
                eff_spans.extend(join_spans(levels, Span::raw(" ")).spans);
                out.push(Line::from(eff_spans));
            }
            if *tab == 0 && out.len() < body_height {
                out.push(Line::from(palette.muted(
                    "Enter switch chat to role · e configure roles in Settings (Ctrl+,)",
                )));
            }
            (
                "Models, Roles & Setup".into(),
                "Enter apply · Tab section · ←/→ effort · Ctrl+R refresh catalog · Esc close"
                    .into(),
                out,
            )
        }

        Overlay::Providers {
            selected,
            login,
            key_prompt,
        } => {
            if let Some(kp) = key_prompt {
                out.push(Line::from(
                    palette.accent(format!("Set API key for {}", kp.provider)),
                ));
                let masked = "•".repeat(kp.input.chars().count());
                out.push(Line::from(format!("Key: {masked}█")));
                out.push(Line::default());
                out.push(Line::from(palette.muted("Enter save key · Esc cancel")));
                return ("Provider Key".into(), "Enter save · Esc cancel".into(), out);
            }

            if let Some(active) = login {
                out.push(Line::from(
                    palette.accent(format!("Logging in to {}", active.provider)),
                ));
                out.push(Line::default());
                match &active.status {
                    AxoLoginStatus::Pending { view } => {
                        if let Some(u) = view.url.as_ref() {
                            out.push(Line::from(palette.accent_soft("Open in browser:")));
                            for wrapped in wrap_text(&u.url, w) {
                                out.push(Line::from(wrapped));
                            }
                            if let Some(inst) = u.instructions.as_deref() {
                                out.extend(wrap_line(Line::from(palette.dim(inst)), w));
                            }
                        }
                        if let Some(dc) = view.device_code.as_ref() {
                            out.push(Line::from(vec![
                                Span::raw("Device code: "),
                                palette.warn(dc.user_code.as_str()),
                                Span::raw(format!("  URL: {}", dc.verification_url)),
                            ]));
                        }
                        if let Some(prog) = view.progress.as_deref() {
                            out.push(Line::from(palette.dim(prog)));
                        }
                        if let Some(q) = view.question.as_ref() {
                            out.push(Line::default());
                            out.push(Line::from(palette.accent_soft(q.message.as_str())));
                            match &q.kind {
                                AxoLoginQuestionKind::Prompt { secret, .. } => {
                                    let shown = if *secret {
                                        "•".repeat(active.answer_input.chars().count())
                                    } else {
                                        active.answer_input.clone()
                                    };
                                    out.push(Line::from(format!("> {shown}█")));
                                }
                                AxoLoginQuestionKind::Select { options } => {
                                    for (i, opt) in options.iter().enumerate() {
                                        if i == active.option_idx {
                                            out.push(
                                                palette.selected_line(
                                                    Line::from(opt.label.clone()),
                                                    w,
                                                ),
                                            );
                                        } else {
                                            out.push(Line::from(format!("  {}", opt.label)));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    AxoLoginStatus::Done => {
                        out.push(Line::from(
                            palette.ok("Login succeeded! Press Esc to return."),
                        ));
                    }
                    AxoLoginStatus::Failed { message } => {
                        out.push(Line::from(palette.err(format!("Login failed: {message}"))));
                    }
                }
                return (
                    "Account Login".into(),
                    "Enter submit · Esc cancel login".into(),
                    out,
                );
            }

            if let Some(payload) = state.providers.as_ref() {
                if let Some(err) = payload.models_file.error.as_deref() {
                    out.push(Line::from(
                        palette.err(format!("models.jsonc error: {err}")),
                    ));
                }
                let start = selected.saturating_sub(8);
                for (i, p) in payload.providers.iter().enumerate().skip(start).take(10) {
                    let st = match &p.status {
                        AxoProviderStatus::Ready => palette.ok("ready"),
                        AxoProviderStatus::NeedsCredentials => palette.muted("needs auth"),
                        AxoProviderStatus::Error { .. } => palette.err("error"),
                    };
                    let src = match &p.source {
                        AxoCredentialSource::Config => "models.jsonc",
                        AxoCredentialSource::ApiKey => "stored key",
                        AxoCredentialSource::Oauth => "oauth",
                        AxoCredentialSource::Env { name } => name.as_str(),
                        AxoCredentialSource::None => "none",
                    };
                    let mut spans = vec![Span::raw(format!("{:<18} ", p.id))];
                    spans.extend(pad_line(Line::from(st), 10).spans);
                    spans.push(Span::raw(format!("  src:{src:<13} ({} models)", p.models)));
                    if p.login {
                        spans.push(Span::raw(" "));
                        spans.push(palette.role_badge(" OAuth "));
                    }
                    let row = Line::from(spans);
                    if i == *selected {
                        out.push(palette.selected_line(row, w));
                    } else {
                        out.push(truncate_line(row, w, Some("…")));
                    }
                }
            } else {
                out.push(Line::from(palette.dim("Loading providers…")));
            }

            if !state.usage.is_empty() {
                out.push(Line::default());
                out.push(Line::from(palette.accent_soft("Subscription Usage")));
                for (prov, acct) in &state.usage {
                    let plan = acct.plan.as_deref().unwrap_or("");
                    for lim in &acct.limits {
                        let pct = lim
                            .used
                            .map(|u| format!("{:.0}%", (u * 100.0).clamp(0.0, 100.0)))
                            .unwrap_or_else(|| "?".into());
                        out.push(Line::from(format!(
                            "  {prov} {plan} · {}: {pct}",
                            lim.label
                        )));
                    }
                }
            }
            (
                "Providers & Accounts".into(),
                "Enter login/key · d remove key · r refresh usage · Esc close".into(),
                out,
            )
        }

        Overlay::Nix { selected } => {
            let Some(nix) = state.nix.as_ref() else {
                out.push(Line::from(palette.dim("Detecting Nix files…")));
                return ("Nix Environment".into(), "Esc close".into(), out);
            };
            if let Some(rec) = nix.selected.as_ref() {
                out.push(Line::from(vec![
                    Span::raw("Active: "),
                    palette.accent_soft(rec.nix_file.as_str()),
                    Span::raw(format!(" ({})", rec.status.as_str())),
                ]));
                if let Some(err) = rec.error_message.as_deref() {
                    out.extend(wrap_line(Line::from(palette.err(err)), w));
                }
            } else {
                out.push(Line::from(
                    palette.dim("No Nix environment selected for this folder."),
                ));
            }
            out.push(Line::default());
            if nix.detected_files.is_empty() {
                out.push(Line::from(
                    palette.muted("No flake.nix, shell.nix, or default.nix found."),
                ));
            } else {
                for (i, file) in nix.detected_files.iter().enumerate() {
                    if i == *selected {
                        out.push(palette.selected_line(Line::from(file.clone()), w));
                    } else {
                        out.push(Line::from(format!("  {file}")));
                    }
                }
            }
            (
                "Nix Environment".into(),
                "Enter select & evaluate · c clear · Esc close".into(),
                out,
            )
        }

        Overlay::Worktrees {
            selected,
            new_branch,
        } => {
            if let Some(branch) = new_branch {
                out.push(Line::from(palette.accent("Create Git Worktree")));
                out.push(Line::from(format!("New branch name: {branch}█")));
                out.push(Line::from(palette.muted(
                    "Creates worktree from HEAD using Axome's default path and worktreeCopy rules.",
                )));
                return (
                    "New Worktree".into(),
                    "Enter create · Esc cancel".into(),
                    out,
                );
            }
            let Some(wt) = state.worktrees.as_ref() else {
                out.push(Line::from(palette.dim("Loading Git worktrees…")));
                return ("Git Worktrees".into(), "Esc close".into(), out);
            };
            for (i, item) in wt.worktrees.iter().enumerate() {
                let cur = if item.is_current { "● " } else { "  " };
                let branch = item.branch.as_deref().unwrap_or("(detached)");
                let main = if item.is_main { " [main]" } else { "" };
                let row = Line::from(vec![
                    Span::raw(format!("{cur}{branch}{main}  ")),
                    palette.muted(item.path.as_str()),
                ]);
                if i == *selected {
                    out.push(palette.selected_line(row, w));
                } else {
                    out.push(truncate_line(row, w, Some("…")));
                }
            }
            (
                "Git Worktrees".into(),
                "Enter switch folder · n create worktree · d remove · Esc close".into(),
                out,
            )
        }

        Overlay::Palette { query, selected } => {
            out.push(Line::from(format!("Search: {query}█")));
            out.push(palette.divider(w));
            let matches = filter_palette(query);
            let sel = (*selected).min(matches.len().saturating_sub(1));
            let start = sel.saturating_sub(10);
            for (i, (cat, label, keys, action)) in matches.iter().enumerate().skip(start).take(13) {
                let cat_pill = match *cat {
                    "Session" => palette.user_badge(" Session "),
                    "Config" => palette.role_badge(" Config  "),
                    "Panel" => palette.ext_badge(" Panel   "),
                    "Project" => palette.skill_badge(" Project "),
                    _ => palette.chip(" Action  "),
                };
                let left = Line::from(vec![cat_pill, Span::raw("  "), palette.bright(*label)]);
                let keys = if *action == PaletteAction::OpenDrawerExtensions
                    && state.focus == crate::state::Focus::Composer
                {
                    ""
                } else {
                    keys
                };
                let row = join_left_right(left, Line::from(palette.muted(keys)), w);
                if i == sel {
                    out.push(palette.selected_line(row, w));
                } else {
                    out.push(row);
                }
            }
            (
                "Command Palette".into(),
                "Enter run · ↑↓ navigate · Ctrl+Bksp word · Esc close".into(),
                out,
            )
        }

        Overlay::RenameTitle { input } => {
            out.push(Line::from(
                palette.dim("Leave blank to clear custom title (re-enables default)."),
            ));
            out.push(Line::from(format!("Title: {input}█")));
            (
                "Rename Chat Title".into(),
                "Enter save · Ctrl+Bksp word · Esc cancel".into(),
                out,
            )
        }

        Overlay::Help => {
            let rows = [
                ("Esc Esc / Ctrl+T", "Session Tree (expands from bottom)"),
                (
                    "Ctrl+P / Ctrl+,",
                    "Command Palette / Settings & Model Roles",
                ),
                ("/resume / Ctrl+S", "Resume or switch sessions"),
                ("Ctrl+M / Ctrl+L", "Models & Roles / Providers & OAuth"),
                (
                    "Ctrl+D / ← → / Tab",
                    "Toggle Panel / Switch top tabs / Sub-tabs",
                ),
                ("Drag seam / < > / m", "Resize or expand Inspector Panel"),
                ("Enter / Shift+Enter", "Send or Steer / Insert newline"),
                (
                    "Alt+Enter / Alt+G",
                    "Queue Follow-up / Edit draft in $EDITOR",
                ),
                (
                    "Ctrl+Bksp / Ctrl+Del",
                    "Delete word backward / forward (everywhere)",
                ),
                ("Ctrl+← → / Ctrl+A E", "Word jump / Line start & end"),
                ("Ctrl+U / K / Z / Y", "Kill line start / end / Undo / Redo"),
                (
                    "Wheel / PgUp / PgDn",
                    "Smooth webpage-like transcript scroll",
                ),
                (
                    "Alt+↑ / [ ] / Alt+O",
                    "Jump turns / Switch branches / Cycle folds",
                ),
                (
                    "Alt+T / Alt+A / Alt+R",
                    "Cycle effort / Focus Ask / Focus Review",
                ),
                ("Esc / Ctrl+Q", "Back out or abort run / Quit"),
            ];
            for (k, d) in rows {
                out.push(Line::from(vec![
                    palette.accent_soft(format!("{k:<22}")),
                    Span::raw(format!("  {d}")),
                ]));
            }
            ("Keyboard & Mouse Controls".into(), "Esc close".into(), out)
        }
    }
}

pub fn filter_palette(
    query: &str,
) -> Vec<&'static (&'static str, &'static str, &'static str, PaletteAction)> {
    let q = query.to_lowercase();
    PALETTE_ENTRIES
        .iter()
        .filter(|(cat, label, keys, _)| {
            q.is_empty() || fuzzy_score(&format!("{cat} {label} {keys}"), &q).is_some()
        })
        .collect()
}

pub fn next_effort(current: ChatThinking, supported: &[ChatThinking]) -> ChatThinking {
    if supported.is_empty() {
        return current;
    }
    let idx = supported.iter().position(|t| *t == current).unwrap_or(0);
    supported[(idx + 1) % supported.len()]
}

#[cfg(test)]
mod model_picker_tests {
    use super::*;
    use crate::state::test_chat;
    use crate::theme::{line_plain_text, ColorDepth, TerminalCaps, ThemeMode};
    use axome_protocol::{
        chat::{ChatAgentInfo, ChatModelCatalog, ChatModelRole},
        settings::EffectiveSettingsPayload,
    };
    use ratatui::style::{Color, Modifier};

    fn plain_caps() -> TerminalCaps {
        TerminalCaps {
            plain: true,
            unicode: true,
            color_depth: ColorDepth::None,
        }
    }

    fn model(selector: String, name: &str) -> ChatModel {
        ChatModel {
            selector,
            provider: "test".into(),
            origin: None,
            name: name.into(),
            thinking: vec![ChatThinking::Off, ChatThinking::High],
            service_tiers: Default::default(),
            context_window: 32_000,
            images: false,
        }
    }

    fn persona(name: String, run_as: ChatAgentRunAs) -> ChatAgentInfo {
        ChatAgentInfo {
            name,
            description: "Handles setup".into(),
            team: false,
            run_as: Some(run_as),
            model: None,
            tools: None,
            bash_read_only: false,
            max_turns: None,
            structured_output: false,
            members: Vec::new(),
            path: None,
        }
    }

    fn picker_state() -> AppState {
        let mut state = AppState::new(String::new());
        let mut catalog = ChatModelCatalog {
            models: (0..14)
                .map(|i| model(format!("test/model-{i:02}"), "Base model"))
                .collect(),
            roles: (0..14)
                .map(|i| ChatModelRole {
                    name: format!("remote-role-{i:02}"),
                    model: None,
                })
                .collect(),
            default_model: None,
            default_thinking: ChatThinking::Medium,
            default_service_tier: ChatServiceTier::Standard,
        };
        catalog
            .models
            .push(model("test/final".into(), "Cache runner"));
        catalog.roles.push(ChatModelRole {
            name: "handoff".into(),
            model: Some("test/stale".into()),
        });
        state.catalog = Some(catalog);
        let mut settings = EffectiveSettingsPayload {
            settings: Default::default(),
            diagnostics: Vec::new(),
        };
        settings
            .settings
            .axo
            .model_roles
            .insert("handoff".into(), "test/zephyr".into());
        state.settings = Some(settings);
        let mut chat = test_chat();
        chat.toolbox.agents = (0..14)
            .map(|i| persona(format!("root-{i:02}"), ChatAgentRunAs::Root))
            .chain([
                persona("anywhere".into(), ChatAgentRunAs::Any),
                persona("child-only".into(), ChatAgentRunAs::Subagent),
            ])
            .collect();
        state.chat = Some(chat);
        state
    }

    fn picker_frame(
        state: &AppState,
        overlay: &Overlay,
        caps: TerminalCaps,
        height: u16,
    ) -> Vec<Line<'static>> {
        let mut rows = vec![Line::default(); usize::from(height)];
        *rows.last_mut().unwrap() = Line::from("status");
        let palette = Palette {
            mode: ThemeMode::Terminal,
            caps,
        };
        if let Some((top, sheet)) = render_overlay_sheet(overlay, state, &palette, 80, height) {
            let bottom = usize::from(height).saturating_sub(1);
            for (i, line) in sheet.into_iter().enumerate() {
                let r = top + i;
                if r < bottom && r < rows.len() {
                    rows[r] = line;
                }
            }
        }
        assert_eq!(line_plain_text(rows.last().unwrap()), "status");
        rows
    }

    fn assert_highlighted<'a>(
        state: &'a AppState,
        tab: usize,
        query: &str,
        selected: usize,
        expected: &str,
    ) -> ModelChoice<'a> {
        let overlay = Overlay::Models {
            tab,
            query: query.into(),
            selected,
            effort_idx: 0,
        };
        let rows = picker_frame(state, &overlay, plain_caps(), 8);
        let plain: Vec<String> = rows.iter().map(line_plain_text).collect();
        let mut highlighted = plain
            .iter()
            .filter_map(|r| r.trim_start().strip_prefix("> "));
        let row = highlighted.next().expect("selected choice is visible");
        assert!(row.trim_start().starts_with(expected), "{row}");
        assert!(highlighted.next().is_none());
        model_choice_at(model_choices(state, tab, query), selected).expect("applicable choice")
    }

    #[test]
    fn short_frames_show_the_choice_enter_will_apply() {
        let mut state = picker_state();
        let far = usize::MAX;
        assert!(matches!(
            assert_highlighted(&state, 0, "", far, "@remote-role-13"),
            ModelChoice::Role(name, None, _) if name == "remote-role-13"
        ));
        assert!(matches!(
            assert_highlighted(&state, 0, "ZEPHYR", far, "@handoff"),
            ModelChoice::Role(name, Some(target), _) if name == "handoff" && target == "test/zephyr"
        ));
        assert!(matches!(
            assert_highlighted(&state, 1, "CACHE", far, "test/final"),
            ModelChoice::Model(model) if model.selector == "test/final"
        ));
        assert!(matches!(
            assert_highlighted(&state, 2, "not a persona query", far, "anywhere"),
            ModelChoice::Persona(Some("anywhere"), "Handles setup")
        ));
        assert!(matches!(
            assert_highlighted(&state, 3, "not a tier query", far, "ultrafast"),
            ModelChoice::Tier(ChatServiceTier::Ultrafast, _)
        ));

        let catalog = state.catalog.as_mut().unwrap();
        catalog.models.truncate(2);
        catalog.roles.clear();
        state.chat.as_mut().unwrap().toolbox.agents.clear();
        assert!(matches!(
            assert_highlighted(&state, 0, "", far, "@handoff"),
            ModelChoice::Role(name, Some(target), _) if name == "handoff" && target == "test/zephyr"
        ));
        assert!(matches!(
            assert_highlighted(&state, 0, "reason", 0, "@reason"),
            ModelChoice::Role(name, None, _) if name == "reason"
        ));
        assert!(matches!(
            assert_highlighted(&state, 1, "", far, "test/model-01"),
            ModelChoice::Model(model) if model.selector == "test/model-01"
        ));
        assert!(matches!(
            assert_highlighted(&state, 2, "", far, "Default"),
            ModelChoice::Persona(None, "built-in harness")
        ));
    }

    #[test]
    fn model_effort_shares_the_preview_bound_and_empty_matches_have_no_choice() {
        let mut state = picker_state();
        let overlay = Overlay::Models {
            tab: 1,
            query: "Cache".into(),
            selected: usize::MAX,
            effort_idx: usize::MAX,
        };
        let rows = picker_frame(
            &state,
            &overlay,
            TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::Ansi16,
            },
            11,
        );
        let effort = rows
            .iter()
            .find(|r| line_plain_text(r).contains("Effort"))
            .unwrap();
        let high_span = effort.spans.iter().find(|s| s.content == " high ").unwrap();
        let off_span = effort.spans.iter().find(|s| s.content == " off ").unwrap();
        assert_eq!(high_span.style.fg, Some(Color::Cyan));
        assert!(high_span
            .style
            .add_modifier
            .contains(Modifier::BOLD | Modifier::REVERSED));
        assert!(!off_span.style.add_modifier.contains(Modifier::REVERSED));

        let Some(ModelChoice::Model(model)) =
            model_choice_at(model_choices(&state, 1, "Cache"), usize::MAX)
        else {
            panic!("expected the filtered model");
        };
        assert_eq!(model_effort(model, usize::MAX), Some(ChatThinking::High));

        state.catalog.as_mut().unwrap().models.pop();
        let rows = picker_frame(&state, &overlay, plain_caps(), 11);
        let plain: Vec<String> = rows.iter().map(line_plain_text).collect();
        assert!(plain.iter().any(|r| r.contains("No matching choices.")));
        assert!(plain.iter().all(|r| !r.trim_start().starts_with("> ")));
        assert!(model_choice_at(model_choices(&state, 1, "Cache"), usize::MAX).is_none());
    }
}
