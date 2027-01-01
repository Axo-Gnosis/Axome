//! Modal overlays rendered on sleek elevated surfaces:
//! - Pi / OMP-style Session Tree (`Ctrl+T`)
//! - Tabbed Settings & Model Roles (`Alt+,`)
//! - Models, Roles, Personas, Effort & Tier picker (`Ctrl+M`)
//! - Sessions switcher (`Ctrl+S`)
//! - Providers, OAuth Login & Subscription Usage (`Ctrl+L`)
//! - Nix environment & Git worktrees
//! - Categorized Command Palette (`Ctrl+P`) and Help (`F1`)

use std::collections::HashSet;
use std::ops::RangeInclusive;

use axome_protocol::{
    axo::{
        AxoAgyState, AxoAgyStatus, AxoAuthState, AxoCredentialSource, AxoLoginQuestionKind,
        AxoLoginStatus, AxoProvider, POLICY_ORIGIN,
    },
    chat::{ChatAgentRunAs, ChatModel, ChatServiceTier, ChatThinking},
    session::ChatRow,
};
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use ratatui::Frame;

use crate::composer::fuzzy_score;
use crate::model_choices::{selectable_roles, RoleChoice};
use crate::session_query::SessionQuery;
use crate::settings_view::{render_settings_content, SettingsModal};
use crate::state::{thinking_label, tier_label, AppState, DrawerKind};
use crate::theme::{
    join_left_right, join_spans, pad_line, truncate_line, truncate_str, wrap_line, wrap_text,
    Palette, Surface,
};
use crate::tree::{render_bottom_tree_sheet, SessionTree, TreeFilter, TreeRow};

/// Active modal overlay rendered as a full-width bottom-anchored sheet.
pub enum Overlay {
    Tree {
        tree: SessionTree,
        filter: TreeFilter,
        query: String,
        /// `tree` flattened for `filter`, `query` and the active branch; see [`Overlay::refresh_tree`].
        rows: Vec<TreeRow>,
        selected: usize,
    },
    Settings(Box<SettingsModal>),
    Sessions {
        query: String,
        selected: usize,
        all_chats: bool,
    },
    Models {
        /// 0 = Roles, 1 = Models, 2 = Personas, 3 = Tiers
        tab: usize,
        query: String,
        selected: usize,
        effort_idx: usize,
    },
    Providers(ProvidersSheet),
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
    JotNote {
        input: String,
    },
    Help,
}

/// The Providers sheet: the highlighted row and the one flow it shows.
#[derive(Default)]
pub struct ProvidersSheet {
    pub selected: usize,
    pub mode: ProvidersMode,
}

#[derive(Default)]
pub enum ProvidersMode {
    #[default]
    List,
    Key(KeyPrompt),
    Login(Box<ActiveLogin>),
}

impl ProvidersSheet {
    /// Appends pasted text to the open key or login answer input.
    pub fn paste(&mut self, text: &str) {
        match &mut self.mode {
            ProvidersMode::List => {}
            ProvidersMode::Key(prompt) => prompt.input.push_str(text.trim()),
            ProvidersMode::Login(login) => login.answer_input.push_str(text.trim()),
        }
    }

    /// The open login still awaiting a terminal status: the only one polled.
    pub fn pending_login(&mut self) -> Option<&mut ActiveLogin> {
        match &mut self.mode {
            ProvidersMode::Login(login)
                if matches!(login.status, AxoLoginStatus::Pending { .. }) =>
            {
                Some(login)
            }
            _ => None,
        }
    }
}

pub struct ActiveLogin {
    /// The provider's display name.
    pub label: String,
    pub login_id: String,
    pub status: AxoLoginStatus,
    pub answer_input: String,
    pub option_idx: usize,
}

pub struct KeyPrompt {
    pub provider: String,
    /// The provider's display name.
    pub label: String,
    /// The folder the key is saved for: set only for a project-contributed provider.
    pub scope: Option<String>,
    pub input: String,
}

/// The display name of `provider`, with its attribution when it has one.
pub fn provider_label(provider: &AxoProvider) -> String {
    match &provider.via {
        Some(via) => format!("{} via {via}", provider.name),
        None => provider.name.clone(),
    }
}

/// What a provider key binding does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAction {
    Login,
    SetKey,
    Remove,
}

/// A key the selected provider row answers to, with its legend hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProviderCommand {
    key: KeyCode,
    action: ProviderAction,
    hint: &'static str,
}

/// The key bindings `provider` permits now, in legend order. The single
/// source for both the hints shown and the keys dispatched.
fn provider_commands(provider: &AxoProvider) -> impl Iterator<Item = ProviderCommand> {
    let bind = |key, action, hint| ProviderCommand { key, action, hint };
    let actions = &provider.actions;
    let enter = if actions.login {
        Some(bind(KeyCode::Enter, ProviderAction::Login, "Enter log in"))
    } else if actions.set_key {
        Some(bind(KeyCode::Enter, ProviderAction::SetKey, "Enter key"))
    } else {
        None
    };
    let key = (actions.login && actions.set_key)
        .then(|| bind(KeyCode::Char('k'), ProviderAction::SetKey, "k key"));
    let remove = actions.logout.then(|| {
        let hint = match provider.source {
            Some(AxoCredentialSource::Oauth | AxoCredentialSource::External { .. }) => "d log out",
            _ => "d remove",
        };
        bind(KeyCode::Char('d'), ProviderAction::Remove, hint)
    });
    [enter, key, remove].into_iter().flatten()
}

/// The action `key` triggers on `provider`, if it permits one.
pub fn provider_action(provider: &AxoProvider, key: KeyCode) -> Option<ProviderAction> {
    provider_commands(provider)
        .find(|command| command.key == key)
        .map(|command| command.action)
}

fn provider_hints(provider: &AxoProvider) -> Vec<&'static str> {
    provider_commands(provider)
        .map(|command| command.hint)
        .collect()
}

/// The Providers row the selection lands on: clamped to the current list, so a
/// reload that shrinks it never leaves the highlight, legend and keys apart.
/// `None` when the list is empty.
pub fn provider_selection(providers: &[AxoProvider], selected: usize) -> Option<usize> {
    providers
        .len()
        .checked_sub(1)
        .map(|last| selected.min(last))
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
    OpenDrawer(DrawerKind),
    JotNote,
    PasteImage,
    CycleFold,
    ToggleTheme,
    ToggleFolderColors,
    ToggleShowImages,
    CycleEffort,
    Compact,
    RegenerateTitle,
    RenameTitle,
    ForkLatest,
    OpenEditor,
    CopyLastReply,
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
        "Switch / Resume Chats",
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
        "Alt+,",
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
        PaletteAction::OpenDrawer(DrawerKind::Plan),
    ),
    (
        "Panel",
        "Inspector: Session Changes & Diffs",
        "",
        PaletteAction::OpenDrawer(DrawerKind::Changes),
    ),
    (
        "Panel",
        "Inspector: Subagents & Teams",
        "",
        PaletteAction::OpenDrawer(DrawerKind::Subagents),
    ),
    (
        "Panel",
        "Inspector: Background Jobs",
        "",
        PaletteAction::OpenDrawer(DrawerKind::Jobs),
    ),
    (
        "Panel",
        "Inspector: Session, Context & Usage",
        "",
        PaletteAction::OpenDrawer(DrawerKind::Session),
    ),
    (
        "Panel",
        "Inspector: Toolbox (Tools/Skills/Modes)",
        "",
        PaletteAction::OpenDrawer(DrawerKind::Toolbox),
    ),
    (
        "Panel",
        "Inspector: Notes (folder notes & note://)",
        "",
        PaletteAction::OpenDrawer(DrawerKind::Notes),
    ),
    (
        "Panel",
        "Inspector: Long-Term Memory",
        "",
        PaletteAction::OpenDrawer(DrawerKind::Memory),
    ),
    (
        "Panel",
        "Inspector: Extensions",
        "Ctrl+E",
        PaletteAction::OpenDrawer(DrawerKind::Extensions),
    ),
    // Folder & Workspace
    ("Folder", "Jot a Folder Note", "", PaletteAction::JotNote),
    (
        "Folder",
        "Nix Environment (detect / evaluate)",
        "",
        PaletteAction::OpenNix,
    ),
    (
        "Folder",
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
        "Toggle Folder Colors",
        "",
        PaletteAction::ToggleFolderColors,
    ),
    (
        "View",
        "Toggle Inline Images (Kitty Graphics)",
        "",
        PaletteAction::ToggleShowImages,
    ),
    (
        "View",
        "Cycle Transcript Fold Level",
        "Alt+O",
        PaletteAction::CycleFold,
    ),
    (
        "View",
        "Paste Image from Clipboard",
        "Alt+V",
        PaletteAction::PasteImage,
    ),
    (
        "View",
        "Copy Last Assistant Reply (OSC 52)",
        "Alt+C",
        PaletteAction::CopyLastReply,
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

pub(crate) enum ModelChoice<'a> {
    Role(RoleChoice<'a>),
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
            selectable_roles(&state.effective_settings().axo, state.catalog.as_ref())
                .filter(|role| {
                    q.is_empty()
                        || fuzzy_score(
                            &format!(
                                "{} {} {}",
                                role.name,
                                role.model.unwrap_or(""),
                                role.description()
                            ),
                            &q,
                        )
                        .is_some()
                })
                .map(ModelChoice::Role)
                .collect()
        }
        1 => {
            let q = query.to_lowercase();
            state
                .models()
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
        _ => {
            if !state.show_tiers() {
                return Vec::new();
            }
            [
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
            .into()
        }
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

pub(crate) fn model_effort(levels: &[ChatThinking], index: usize) -> Option<ChatThinking> {
    levels
        .get(bounded_model_index(index, levels.len()))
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

impl Overlay {
    /// Re-flattens an open tree after the active branch or session changed.
    /// The captured tree keeps its rows, so the selected index stays put.
    pub fn refresh_tree(&mut self, state: &AppState) {
        if let Overlay::Tree {
            tree,
            filter,
            query,
            rows,
            selected,
        } = self
        {
            *rows = visible_tree_rows(tree, state, *filter, query);
            *selected = (*selected).min(rows.len().saturating_sub(1));
        }
    }
}

/// The host returns newest first.
pub fn filter_sessions<'a>(
    chats: &'a [ChatRow],
    folder: Option<&str>,
    query: &str,
) -> Vec<&'a ChatRow> {
    let parsed = SessionQuery::parse(query);
    chats
        .iter()
        .filter(|row| folder.is_none_or(|path| row.folder_path == path) && parsed.matches(row))
        .collect()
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
    let (fw, bottom_row_exclusive) = sheet_frame(overlay, width, height);

    if let Overlay::Tree {
        filter,
        query,
        rows,
        selected,
        ..
    } = overlay
    {
        return render_bottom_tree_sheet(
            rows,
            *selected,
            *filter,
            query,
            state.capabilities().can_navigate,
            state.can_fork(),
            palette,
            fw,
            bottom_row_exclusive,
        );
    }

    let max_sheet_h = max_sheet_height(bottom_row_exclusive)?;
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

/// The sheet's frame width and the row its bottom edge stops above. Models
/// and Providers lay out against the real height; other sheets against at least 12 rows.
fn sheet_frame(overlay: &Overlay, width: u16, height: u16) -> (usize, usize) {
    let min_height = if matches!(overlay, Overlay::Models { .. } | Overlay::Providers(_)) {
        0
    } else {
        12
    };
    (
        usize::from(width.max(30)),
        usize::from(height.max(min_height)).saturating_sub(1),
    )
}

/// The tallest a non-tree sheet may grow above `bottom_row_exclusive`, or
/// `None` when the frame cannot hold one.
fn max_sheet_height(bottom_row_exclusive: usize) -> Option<usize> {
    (bottom_row_exclusive >= 6).then(|| {
        ((bottom_row_exclusive * 78) / 100)
            .max(7)
            .min(bottom_row_exclusive - 1)
    })
}

/// Whether a terminal `height` rows tall shows at least one Providers row. Uses
/// the same frame as rendering: Providers has no minimum height.
fn providers_sheet_shows_rows(height: u16) -> bool {
    max_sheet_height(usize::from(height).saturating_sub(1)).is_some_and(|h| h > SHEET_CHROME_ROWS)
}

/// The provider that credential keys act on in a terminal `height` rows tall: the
/// highlighted row, or `None` when the list is empty or no row is visible.
pub fn provider_target(
    providers: &[AxoProvider],
    selected: usize,
    height: u16,
) -> Option<&AxoProvider> {
    let i =
        provider_selection(providers, selected).filter(|_| providers_sheet_shows_rows(height))?;
    Some(&providers[i])
}

/// The most provider rows the sheet lists at once, leaving the rest of the body for usage.
const MAX_PROVIDER_ROWS: usize = 10;

/// The Providers rows that fit a body budget, measured in lines.
#[derive(Debug, PartialEq, Eq)]
struct ProviderWindow {
    /// The highlighted row: the selection, clamped to the list.
    selected: usize,
    rows: RangeInclusive<usize>,
    /// Whether the `models.jsonc` error banner fits above the rows.
    banner: bool,
}

/// Spends one line on the selected row, then its problem, then the banner, and
/// fills what remains with whole neighboring rows, alternating above and below,
/// up to [`MAX_PROVIDER_ROWS`]. The selected row's problem is shown whenever
/// `budget` exceeds one line. `None` when there is no row or no line to show it on.
fn provider_window(
    providers: &[AxoProvider],
    selected: usize,
    budget: usize,
    banner: bool,
) -> Option<ProviderWindow> {
    let selected = provider_selection(providers, selected).filter(|_| budget > 0)?;
    let lines = |i: usize| 1 + usize::from(providers[i].problem.is_some());
    let mut used = lines(selected).min(budget);
    let banner = banner && used < budget;
    used += usize::from(banner);

    let (mut first, mut last) = (selected, selected);
    loop {
        let mut grew = false;
        for below in [false, true] {
            let next = if below {
                Some(last + 1).filter(|&i| i < providers.len())
            } else {
                first.checked_sub(1)
            };
            let fits =
                |&i: &usize| last - first + 1 < MAX_PROVIDER_ROWS && used + lines(i) <= budget;
            if let Some(i) = next.filter(fits) {
                used += lines(i);
                if below {
                    last = i;
                } else {
                    first = i;
                }
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    Some(ProviderWindow {
        selected,
        rows: first..=last,
        banner,
    })
}

/// "blocked", naming the blockers other than Axome's own settings; `None` when unblocked.
fn blocked_label(blocked_by: &[String]) -> Option<String> {
    if blocked_by.is_empty() {
        return None;
    }
    let others: Vec<&str> = blocked_by
        .iter()
        .map(String::as_str)
        .filter(|origin| *origin != POLICY_ORIGIN)
        .collect();
    Some(if others.is_empty() {
        "blocked".to_owned()
    } else {
        format!("blocked by {}", others.join(", "))
    })
}

fn provider_row(p: &AxoProvider, palette: &Palette) -> Line<'static> {
    let st = match (&p.problem, p.state) {
        (Some(_), _) => palette.err("attention"),
        (None, AxoAuthState::SignedIn) => palette.ok("signed in"),
        (None, AxoAuthState::NotNeeded) => palette.ok("no auth"),
        (None, AxoAuthState::SignedOut) => palette.muted("signed out"),
    };
    let src = match &p.source {
        Some(AxoCredentialSource::Config) => "models.jsonc".to_owned(),
        Some(AxoCredentialSource::ApiKey) => "stored key".to_owned(),
        Some(AxoCredentialSource::Oauth) => "oauth".to_owned(),
        Some(AxoCredentialSource::Env { name }) => name.clone(),
        Some(AxoCredentialSource::External { label }) => format!("external ({label})"),
        None => "none".to_owned(),
    };
    let mut spans = vec![Span::raw(format!("{:<18} ", provider_label(p)))];
    spans.extend(pad_line(Line::from(st), 11).spans);
    spans.push(Span::raw(format!(
        "  src:{src:<13} ({} / {} models)",
        p.shown, p.models
    )));
    if let Some(blocked) = blocked_label(&p.blocked_by) {
        spans.push(Span::raw(" "));
        spans.push(palette.warn(blocked));
    }
    if p.id != p.name {
        spans.push(Span::raw(" "));
        spans.push(palette.dim(p.id.clone()));
    }
    let hints = provider_hints(p);
    if !hints.is_empty() {
        spans.push(Span::raw("  "));
        spans.push(palette.muted(format!("[{}]", hints.join(" · "))));
    }
    Line::from(spans)
}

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
            all_chats,
        } => {
            let scope = if *all_chats {
                "All Chats"
            } else {
                "Current Folder"
            };
            out.push(Line::from(vec![
                Span::raw(format!("Search: {query}█   ")),
                palette.chip(format!(" {scope} ")),
                Span::raw("  "),
                palette.dim("is:done · path: · model: · when:today|week|month"),
            ]));
            out.push(palette.divider(w));

            let filtered = filter_sessions(
                &state.chats,
                (!*all_chats).then_some(state.folder.as_str()),
                query,
            );
            let selected = (*selected).min(filtered.len().saturating_sub(1));
            if filtered.is_empty() {
                out.push(Line::from(
                    palette.dim("No matching chats. Press Ctrl+N to start a new chat."),
                ));
            } else {
                let start = selected.saturating_sub(10);
                for (i, s) in filtered.iter().enumerate().skip(start).take(12) {
                    let done = if s.done { "[done] " } else { "" };
                    let active = if state.session_id() == Some(s.session_id.as_str()) {
                        "● "
                    } else {
                        "  "
                    };
                    let title = crate::state::chat_title(s);
                    let folder_tag = if *all_chats {
                        let folder = &s.folder_path;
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
                            "{active}{done}{folder_tag}{}  ",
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
                "Chats".into(),
                "Enter open · Tab scope · Alt+A done · Alt+X close · Ctrl+N new".into(),
                out,
            )
        }

        Overlay::Models {
            tab,
            query,
            selected,
            effort_idx,
        } => {
            let show_tiers = state.show_tiers();
            let active_tab = if *tab == 3 && !show_tiers { 1 } else { *tab };
            let choices = model_choices(state, active_tab, query);
            let sel = bounded_model_index(*selected, choices.len());
            let current = state
                .chat
                .as_ref()
                .and_then(|c| c.live.selected.model.as_deref());
            let effort_levels = match choices.get(sel) {
                Some(ModelChoice::Model(model)) if body_height >= 3 => {
                    let levels = state.thinking_levels(&model.selector);
                    (!levels.is_empty()).then_some(levels)
                }
                _ => None,
            };
            if body_height >= 2 {
                let labels: &[&str] = if show_tiers {
                    &["Roles", "Models", "Personas", "Tiers"]
                } else {
                    &["Roles", "Models", "Personas"]
                };
                let tab_spans: Vec<Span<'static>> = labels
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        if i == active_tab {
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
            if body_height >= 3 + usize::from(effort_levels.is_some()) {
                out.push(palette.divider(w));
            }
            let choice_rows = body_height - out.len() - usize::from(effort_levels.is_some());
            if choices.is_empty() {
                out.push(Line::from(palette.dim(
                    if active_tab == 1 && state.catalog.is_none() && state.models().next().is_none()
                    {
                        "Model catalog loading…"
                    } else {
                        "No matching choices."
                    },
                )));
            }
            let start = sel.saturating_sub(choice_rows.saturating_sub(1));
            for (i, choice) in choices.iter().enumerate().skip(start).take(choice_rows) {
                let row: Line<'static> = match choice {
                    ModelChoice::Role(role) => {
                        let pill = palette.role_badge(format!(" @{:<8} ", role.name));
                        let target = role
                            .model
                            .map(|m| palette.accent_soft(m))
                            .unwrap_or_else(|| palette.muted(role.missing_target()));
                        let mut spans = vec![pill, Span::raw("  ")];
                        spans.extend(pad_line(Line::from(target), 28).spans);
                        spans.push(Span::raw("  "));
                        spans.push(palette.dim(role.description()));
                        Line::from(spans)
                    }
                    ModelChoice::Model(model) => {
                        let cur = if current == Some(model.selector.as_str()) {
                            "● "
                        } else {
                            "  "
                        };
                        let mut spans = vec![
                            Span::raw(cur),
                            palette.bright(model.selector.as_str()),
                            Span::raw("  "),
                            palette.dim(model.name.as_str()),
                        ];
                        if model.context_window > 0 {
                            spans.push(Span::raw("  "));
                            spans
                                .push(palette.muted(format!("[{}k]", model.context_window / 1000)));
                        }
                        if state.crosses_backend(model) {
                            spans.push(Span::raw(" "));
                            spans.push(palette.warn("[switch]"));
                        }
                        Line::from(spans)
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
            if let Some(levels) = effort_levels {
                let effort = model_effort(levels, *effort_idx);
                let level_spans: Vec<Span<'static>> = levels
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
                eff_spans.extend(join_spans(level_spans, Span::raw(" ")).spans);
                out.push(Line::from(eff_spans));
            }
            if active_tab == 0 && out.len() < body_height {
                out.push(Line::from(palette.muted(
                    "Enter switch chat to role · e configure roles in Settings (Alt+,)",
                )));
            }
            (
                "Models, Roles & Setup".into(),
                "Enter apply · Tab section · ←/→ effort · Ctrl+R refresh catalog · Esc close"
                    .into(),
                out,
            )
        }

        Overlay::Providers(sheet) => {
            render_providers_content(sheet, state, palette, w, body_height)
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
            let matches = filter_palette(query, state);
            let sel = (*selected).min(matches.len().saturating_sub(1));
            let start = sel.saturating_sub(10);
            for (i, (cat, label, keys, action)) in matches.iter().enumerate().skip(start).take(13) {
                let cat_pill = match *cat {
                    "Session" => palette.user_badge(" Session "),
                    "Config" => palette.role_badge(" Config  "),
                    "Panel" => palette.ext_badge(" Panel   "),
                    "Folder" => palette.skill_badge(" Folder  "),
                    _ => palette.chip(" Action  "),
                };
                let display_label = if *action == PaletteAction::ForkLatest
                    && !state.capabilities().can_fork_at_entry
                {
                    "Fork Latest"
                } else {
                    *label
                };
                let left = Line::from(vec![
                    cat_pill,
                    Span::raw("  "),
                    palette.bright(display_label),
                ]);
                let keys = if *action == PaletteAction::OpenDrawer(DrawerKind::Extensions)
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

        Overlay::JotNote { input } => {
            out.push(Line::from(palette.dim(
                "Saved to .axome/notes.db; reference in chat with # or note://<id>.",
            )));
            out.push(Line::from(format!("Note: {input}█")));
            (
                "Jot Folder Note".into(),
                "Enter save · Ctrl+Bksp word · Esc cancel".into(),
                out,
            )
        }

        Overlay::Help => {
            let rows = [
                ("Esc Esc / Ctrl+T", "Session Tree (expands from bottom)"),
                ("Ctrl+P / Alt+,", "Command Palette / Settings & Model Roles"),
                (
                    "/resume / Ctrl+S",
                    "Switch chats · Tab for All Chats · Alt+A done",
                ),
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
                ("Alt+C / Alt+V", "Copy last reply (OSC 52) / Paste image"),
                ("!cmd / !!cmd", "Local Nix shell / Run & attach output"),
                ("@ / #", "Mention files / Mention folder notes"),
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

/// The Providers sheet body: the key prompt, the login flow, or the list.
fn render_providers_content(
    sheet: &ProvidersSheet,
    state: &AppState,
    palette: &Palette,
    w: usize,
    body_height: usize,
) -> (String, String, Vec<Line<'static>>) {
    let mut out: Vec<Line<'static>> = Vec::new();
    let selected = sheet.selected;
    match &sheet.mode {
        ProvidersMode::List => {}
        ProvidersMode::Key(kp) => {
            out.push(Line::from(
                palette.accent(format!("Set API key for {}", kp.label)),
            ));
            let masked = "•".repeat(kp.input.chars().count());
            out.push(Line::from(format!("Key: {masked}█")));
            out.push(Line::default());
            out.push(Line::from(palette.muted("Enter save key · Esc cancel")));
            return ("Provider Key".into(), "Enter save · Esc cancel".into(), out);
        }
        ProvidersMode::Login(active) => {
            out.push(Line::from(
                palette.accent(format!("Logging in to {}", active.label)),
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
                                            palette.selected_line(Line::from(opt.label.clone()), w),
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
    }

    if let Some(payload) = state.providers.as_ref() {
        let models_error = payload.models_file.error.as_deref();
        let banner = |err: &str| {
            truncate_line(
                Line::from(palette.err(format!("models.jsonc error: {err}"))),
                w,
                Some("…"),
            )
        };
        // The rows never exceed `body_height`, so the selection is never
        // clipped by the sheet.
        match provider_window(
            &payload.providers,
            selected,
            body_height,
            models_error.is_some(),
        ) {
            Some(window) => {
                if let Some(err) = models_error.filter(|_| window.banner) {
                    out.push(banner(err));
                }
                for i in window.rows {
                    let p = &payload.providers[i];
                    let row = provider_row(p, palette);
                    if i == window.selected {
                        out.push(palette.selected_line(row, w));
                    } else {
                        out.push(truncate_line(row, w, Some("…")));
                    }
                    let shown = i != window.selected || body_height > 1;
                    if let Some(problem) = p.problem.as_ref().filter(|_| shown) {
                        out.push(truncate_line(
                            Line::from(palette.err(format!("  {problem}"))),
                            w,
                            Some("…"),
                        ));
                    }
                }
            }
            None => out.extend(models_error.map(banner)),
        }
        if out.len() < body_height {
            out.push(agy_status_line(&payload.agy, palette, w));
        }
    } else {
        out.push(Line::from(palette.dim("Loading providers…")));
    }

    // Usage takes only the lines the providers left: spacing, heading and
    // at least one limit, or nothing.
    let usage_lines = state.usage.iter().flat_map(|(prov, acct)| {
        let plan = acct.plan.as_deref().unwrap_or("");
        acct.limits.iter().map(move |lim| {
            let pct = lim
                .used
                .map(|u| format!("{:.0}%", (u * 100.0).clamp(0.0, 100.0)))
                .unwrap_or_else(|| "?".into());
            Line::from(format!("  {prov} {plan} · {}: {pct}", lim.label))
        })
    });
    let remaining = body_height.saturating_sub(out.len());
    if !state.usage.is_empty() && remaining >= 3 {
        out.push(Line::default());
        out.push(Line::from(palette.accent_soft("Subscription Usage")));
        out.extend(usage_lines.take(remaining - 2));
    }
    // The sheet header already offers Esc.
    let mut legend = state
        .providers
        .as_ref()
        .and_then(|payload| {
            let i = provider_selection(&payload.providers, selected)?;
            Some(provider_hints(&payload.providers[i]))
        })
        .unwrap_or_default();
    legend.push("r refresh usage");
    ("Providers & Accounts".into(), legend.join(" · "), out)
}

fn agy_status_line(agy: &AxoAgyStatus, palette: &Palette, w: usize) -> Line<'static> {
    let status = match agy.state {
        AxoAgyState::Off => palette.muted("Off"),
        AxoAgyState::Installing => palette.warn("Installing…"),
        AxoAgyState::Ready => match agy.version.as_deref() {
            Some(v) => {
                let clean = v.strip_prefix('v').unwrap_or(v);
                palette.ok(format!("Ready v{clean}"))
            }
            None => palette.ok("Ready"),
        },
        AxoAgyState::Failed => match agy.error.as_deref() {
            Some(err) => palette.err(format!("Failed: {err}")),
            None => palette.err("Failed"),
        },
    };
    truncate_line(
        Line::from(vec![palette.accent_soft("AGY: "), status]),
        w,
        Some("…"),
    )
}

pub fn filter_palette(
    query: &str,
    state: &AppState,
) -> Vec<&'static (&'static str, &'static str, &'static str, PaletteAction)> {
    let q = query.to_lowercase();
    let capabilities = state.chat.as_ref().map(|c| c.capabilities);
    PALETTE_ENTRIES
        .iter()
        .filter(|(_, _, _, action)| match (capabilities, action) {
            (Some(caps), PaletteAction::Compact) => caps.can_compact,
            (Some(caps), PaletteAction::CycleEffort) => caps.can_switch_thinking,
            (_, PaletteAction::ForkLatest) => state.can_fork(),
            _ => true,
        })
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
        axo::{
            AxoAccountUsage, AxoAuthActions, AxoAuthMethods, AxoModelsFile, AxoProvidersPayload,
            AxoUsageLimit,
        },
        chat::{ChatAgentInfo, ChatCapabilities, ChatModelCatalog, ChatModelRole},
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
            provider_name: "Test".into(),
            via: None,
            origin: None,
            backend: axome_protocol::chat::ChatBackend::Native,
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
            roles: std::iter::once(ChatModelRole {
                name: "default".into(),
                model: Some("test/model-00".into()),
            })
            .chain((0..14).map(|i| ChatModelRole {
                name: format!("remote-role-{i:02}"),
                model: None,
            }))
            .collect(),
            default_model: Some("test/model-00".into()),
            default_thinking: ChatThinking::Medium,
            default_service_tier: ChatServiceTier::Standard,
            keeps_service_tier: false,
            personas: vec![],
            default_agent: None,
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
            folder_tone: None,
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
        let roles: Vec<_> =
            selectable_roles(&state.effective_settings().axo, state.catalog.as_ref()).collect();
        let defaults: Vec<_> = roles.iter().filter(|r| r.name == "default").collect();
        assert_eq!(
            defaults.len(),
            1,
            "catalog @default must not duplicate the built-in"
        );
        assert_eq!(defaults[0].model, Some("test/model-00"));
        let far = usize::MAX;
        assert!(matches!(
            assert_highlighted(&state, 0, "", far, "@remote-role-13"),
            ModelChoice::Role(RoleChoice {
                name: "remote-role-13",
                model: None,
                ..
            })
        ));
        assert!(matches!(
            assert_highlighted(&state, 0, "ZEPHYR", far, "@handoff"),
            ModelChoice::Role(RoleChoice {
                name: "handoff",
                model: Some("test/zephyr"),
                ..
            })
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
            ModelChoice::Role(RoleChoice {
                name: "handoff",
                model: Some("test/zephyr"),
                ..
            })
        ));
        assert!(matches!(
            assert_highlighted(&state, 0, "reason", 0, "@reason"),
            ModelChoice::Role(RoleChoice {
                name: "reason",
                model: None,
                ..
            })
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
        assert_eq!(
            model_effort(&model.thinking, usize::MAX),
            Some(ChatThinking::High)
        );

        state.catalog.as_mut().unwrap().models.pop();
        let rows = picker_frame(&state, &overlay, plain_caps(), 11);
        let plain: Vec<String> = rows.iter().map(line_plain_text).collect();
        assert!(plain.iter().any(|r| r.contains("No matching choices.")));
        assert!(plain.iter().all(|r| !r.trim_start().starts_with("> ")));
        assert!(model_choice_at(model_choices(&state, 1, "Cache"), usize::MAX).is_none());
    }

    fn provider(i: usize, actions: AxoAuthActions) -> AxoProvider {
        AxoProvider {
            id: format!("prov-{i:02}"),
            name: format!("Provider {i:02}"),
            via: None,
            origin: None,
            origin_project: false,
            hides: None,
            methods: AxoAuthMethods {
                key: None,
                login: actions.login,
                external: false,
            },
            state: AxoAuthState::SignedOut,
            source: None,
            actions,
            problem: None,
            supports_usage: false,
            driver: false,
            models: 1,
            shown: 1,
            blocked_by: Vec::new(),
        }
    }

    #[test]
    fn providers_sheet_keeps_the_selected_row_visible() {
        let mut providers: Vec<_> = (0..18)
            .map(|i| provider(i, AxoAuthActions::default()))
            .collect();
        for i in [1, 3, 5, 7, 8] {
            providers[i].problem = Some(format!("credential problem {i}"));
        }
        let mut state = AppState::new(String::new());
        state.providers = Some(AxoProvidersPayload {
            providers,
            models_file: AxoModelsFile {
                path: "models.jsonc".into(),
                error: Some("bad json".into()),
            },
            policy_rules: Default::default(),
            pi: axome_protocol::axo::AxoPiStatus {
                enabled: false,
                credentials: Default::default(),
                state: axome_protocol::axo::AxoPiState::Off,
                set_up: false,
                error: None,
            },
            agy: axome_protocol::axo::AxoAgyStatus {
                enabled: false,
                binary: Default::default(),
                credentials: Default::default(),
                state: axome_protocol::axo::AxoAgyState::Off,
                version: None,
                source: None,
                path: None,
                error: None,
            },
        });
        state.usage.insert(
            "prov-03".into(),
            AxoAccountUsage {
                plan: Some("pro".into()),
                account: None,
                limits: vec![AxoUsageLimit {
                    id: "weekly".into(),
                    label: "Weekly".into(),
                    used: Some(0.25),
                    remaining: None,
                    resets_at: None,
                    window_ms: None,
                    model: None,
                    spend: None,
                }],
                fetched_at: None,
                observed_at: None,
            },
        );

        let overlay = Overlay::Providers(ProvidersSheet {
            selected: 8,
            ..Default::default()
        });
        let body = |height| -> Vec<String> {
            let frame = picker_frame(&state, &overlay, plain_caps(), height);
            frame[..frame.len() - 1]
                .iter()
                .map(line_plain_text)
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty() && !r.chars().all(|c| c == '─'))
                .skip(1) // header
                .collect()
        };

        for height in [7, 9, 12, 18, 40] {
            let rows = body(height);
            let highlighted: Vec<_> = rows.iter().filter(|r| r.starts_with("> ")).collect();
            assert_eq!(highlighted.len(), 1, "height {height}: {rows:?}");
            assert!(
                highlighted[0].starts_with("> Provider 08"),
                "{height}: {rows:?}"
            );
            if height >= 9 {
                assert!(rows[0].starts_with("models.jsonc error"), "{rows:?}");
                assert!(rows.iter().any(|r| r.contains("credential problem 8")));
            }
            let provider_rows = rows
                .iter()
                .filter(|r| r.trim_start_matches("> ").starts_with("Provider "))
                .count();
            assert!(provider_rows <= MAX_PROVIDER_ROWS, "{height}: {rows:?}");
        }
        // One body line: only the selected name, no banner or problem.
        assert_eq!(body(7).len(), 1);
        assert!(providers_sheet_shows_rows(7));

        // A tall sheet caps the list and leaves room for usage.
        let rows = body(40);
        let provider_rows = rows
            .iter()
            .filter(|r| r.trim_start_matches("> ").starts_with("Provider "))
            .count();
        assert_eq!(provider_rows, MAX_PROVIDER_ROWS, "{rows:?}");
        assert!(rows.iter().any(|r| r == "Subscription Usage"), "{rows:?}");
        assert!(
            rows.iter().any(|r| r == "prov-03 pro · Weekly: 25%"),
            "{rows:?}"
        );

        // Too short to render: no sheet and no row for actions to act on.
        assert!(render_overlay_sheet(
            &overlay,
            &state,
            &Palette {
                mode: ThemeMode::Terminal,
                caps: plain_caps(),
                folder_tone: None,
            },
            80,
            6
        )
        .is_none());
        assert!(!providers_sheet_shows_rows(6));
        let providers = &state.providers.as_ref().unwrap().providers;
        assert!(provider_target(providers, 8, 6).is_none());
        assert!(provider_target(&[], 0, 40).is_none());
    }

    #[test]
    fn providers_sheet_follows_a_shrunk_list() {
        let login = AxoAuthActions {
            login: true,
            ..Default::default()
        };
        let mut providers: Vec<_> = (0..3).map(|i| provider(i, login)).collect();
        providers[2].actions = AxoAuthActions {
            logout: true,
            ..Default::default()
        };
        providers[2].source = Some(AxoCredentialSource::Oauth);
        let mut state = AppState::new(String::new());
        state.providers = Some(AxoProvidersPayload {
            providers,
            models_file: AxoModelsFile {
                path: "models.jsonc".into(),
                error: None,
            },
            policy_rules: Default::default(),
            pi: axome_protocol::axo::AxoPiStatus {
                enabled: false,
                credentials: Default::default(),
                state: axome_protocol::axo::AxoPiState::Off,
                set_up: false,
                error: None,
            },
            agy: axome_protocol::axo::AxoAgyStatus {
                enabled: false,
                binary: Default::default(),
                credentials: Default::default(),
                state: axome_protocol::axo::AxoAgyState::Off,
                version: None,
                source: None,
                path: None,
                error: None,
            },
        });
        // The selection predates a reload that shrank the list.
        let overlay = Overlay::Providers(ProvidersSheet {
            selected: 8,
            ..Default::default()
        });
        let palette = Palette {
            mode: ThemeMode::Terminal,
            caps: plain_caps(),
            folder_tone: None,
        };
        let (_, sheet) = render_overlay_sheet(&overlay, &state, &palette, 200, 20).unwrap();
        let plain: Vec<String> = sheet.iter().map(line_plain_text).collect();
        let highlighted: Vec<_> = plain
            .iter()
            .filter(|r| r.trim_start().starts_with("> "))
            .collect();
        assert_eq!(highlighted.len(), 1, "{plain:?}");
        assert!(highlighted[0].contains("> Provider 02"), "{plain:?}");

        let header = plain
            .iter()
            .find(|r| r.contains("Providers & Accounts"))
            .unwrap();
        assert!(header.contains("d log out · r refresh usage"), "{header}");
        assert!(!header.contains("Enter log in"), "{header}");
        assert_eq!(header.to_lowercase().matches("esc").count(), 1, "{header}");

        let providers = &state.providers.as_ref().unwrap().providers;
        let target = provider_target(providers, 8, 20).unwrap();
        assert_eq!(target.id, "prov-02");
        assert_eq!(
            provider_action(target, KeyCode::Char('d')),
            Some(ProviderAction::Remove)
        );
        assert_eq!(provider_action(target, KeyCode::Enter), None);
    }

    #[test]
    fn provider_bindings_follow_permissions() {
        use KeyCode::{Char, Enter};
        use ProviderAction::{Login, Remove, SetKey};
        let matrix = [
            // (set_key, login, logout) -> Enter, k, d
            ((true, true, false), [Some(Login), Some(SetKey), None]),
            ((false, true, false), [Some(Login), None, None]),
            ((true, false, false), [Some(SetKey), None, None]),
            ((false, false, true), [None, None, Some(Remove)]),
            (
                (true, true, true),
                [Some(Login), Some(SetKey), Some(Remove)],
            ),
            ((false, false, false), [None, None, None]),
        ];
        for ((set_key, login, logout), expected) in matrix {
            let p = provider(
                0,
                AxoAuthActions {
                    set_key,
                    login,
                    logout,
                },
            );
            let got = [Enter, Char('k'), Char('d')].map(|key| provider_action(&p, key));
            assert_eq!(got, expected, "{:?}", p.actions);
            assert_eq!(provider_hints(&p).len(), expected.iter().flatten().count());
            assert_eq!(provider_action(&p, Char('x')), None);
        }

        let mut p = provider(
            0,
            AxoAuthActions {
                logout: true,
                ..Default::default()
            },
        );
        for (source, hint) in [
            (None, "d remove"),
            (Some(AxoCredentialSource::ApiKey), "d remove"),
            (Some(AxoCredentialSource::Oauth), "d log out"),
            (
                Some(AxoCredentialSource::External {
                    label: "cli".into(),
                }),
                "d log out",
            ),
        ] {
            p.source = source;
            assert_eq!(provider_hints(&p), [hint]);
        }
    }

    #[test]
    fn dynamic_driver_models_capabilities_and_agy_status() {
        let mut state = picker_state();
        let mut agy_model = model("agy/gemini-3-pro".into(), "Gemini 3 Pro");
        agy_model.provider = "agy".into();
        agy_model.provider_name = "Antigravity".into();
        agy_model.thinking = vec![ChatThinking::Low, ChatThinking::High];
        agy_model.context_window = 0;
        agy_model.backend = axome_protocol::chat::ChatBackend::Driver {
            driver: "agy".into(),
        };
        let native = model("test/model-00".into(), "Base model");

        let chat = state.chat.as_mut().unwrap();
        chat.backend = axome_protocol::chat::ChatBackend::Driver {
            driver: "agy".into(),
        };
        chat.capabilities = ChatCapabilities {
            can_switch_model: true,
            can_switch_thinking: true,
            ..Default::default()
        };
        chat.live.selected.model = Some("agy/gemini-3-pro".into());
        chat.live.available_models = vec![agy_model];
        chat.live.available_thinking = vec![ChatThinking::Low, ChatThinking::High];

        assert!(!state.show_tiers());
        assert!(model_choices(&state, 3, "").is_empty());
        assert!(state.crosses_backend(&native));
        assert!(!state.crosses_backend(&state.chat.as_ref().unwrap().live.available_models[0]));

        let models = model_choices(&state, 1, "gemini");
        assert_eq!(models.len(), 1);
        let ModelChoice::Model(found) = models[0] else {
            panic!("expected live driver model");
        };
        assert_eq!(found.selector, "agy/gemini-3-pro");
        assert_eq!(
            state.thinking_levels(&found.selector),
            &[ChatThinking::Low, ChatThinking::High]
        );

        let palette_actions: Vec<_> = filter_palette("", &state)
            .into_iter()
            .map(|(_, _, _, action)| *action)
            .collect();
        assert!(!palette_actions.contains(&PaletteAction::Compact));
        assert!(!palette_actions.contains(&PaletteAction::ForkLatest));
        assert!(palette_actions.contains(&PaletteAction::CycleEffort));

        let pal = Palette {
            mode: ThemeMode::Terminal,
            caps: plain_caps(),
            folder_tone: None,
        };
        let status = |st, ver: Option<&str>, err: Option<&str>| {
            line_plain_text(&agy_status_line(
                &AxoAgyStatus {
                    enabled: st != AxoAgyState::Off,
                    binary: Default::default(),
                    credentials: Default::default(),
                    state: st,
                    version: ver.map(str::to_owned),
                    source: None,
                    path: None,
                    error: err.map(str::to_owned),
                },
                &pal,
                80,
            ))
        };
        assert_eq!(status(AxoAgyState::Off, None, None), "AGY: Off");
        assert_eq!(
            status(AxoAgyState::Installing, None, None),
            "AGY: Installing…"
        );
        assert_eq!(
            status(AxoAgyState::Ready, Some("v1.2.3"), None),
            "AGY: Ready v1.2.3"
        );
        assert_eq!(
            status(AxoAgyState::Failed, None, Some("boom")),
            "AGY: Failed: boom"
        );
    }
}

#[cfg(test)]
mod tree_tests {
    use super::*;
    use crate::state::test_chat;
    use crate::tree::jump_branch;
    use axome_protocol::chat::{ChatEntry, ChatEntryBody};
    use axome_protocol::chat::{
        ChatTreeAssistantBlock, ChatTreeJournal, ChatTreeRecord, ChatTreeRecordKind,
    };

    fn record(id: &str, parent: Option<&str>, kind: ChatTreeRecordKind) -> ChatTreeRecord {
        ChatTreeRecord {
            id: id.into(),
            parent_id: parent.map(Into::into),
            kind,
        }
    }

    /// Only entry IDs matter to the flatten; bodies are irrelevant here.
    fn state_on(ids: &[&str]) -> AppState {
        let mut chat = test_chat();
        chat.entries = ids
            .iter()
            .map(|id| ChatEntry {
                id: (*id).into(),
                timestamp: String::new(),
                body: ChatEntryBody::User {
                    parts: vec![],
                    anchor: None,
                    siblings: vec![],
                    from: None,
                    keywords: vec![],
                    request_id: None,
                },
            })
            .collect();
        let mut state = AppState::new("/p".into());
        state.chat = Some(chat);
        state
    }

    #[test]
    fn open_tree_refresh_keeps_selection_and_real_entry_ids() {
        let user = |text: &str| ChatTreeRecordKind::User { text: text.into() };
        let tool = || ChatTreeAssistantBlock::Tool {
            name: "tool".into(),
            arguments: serde_json::Value::Null,
        };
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
                record("b", Some("a"), user("pick B")),
                record("c", Some("a"), user("pick C")),
            ],
            labels: vec![],
        })
        .unwrap();

        // Query hides the assistant's expanded tail; only the two branch tips remain.
        let mut state = state_on(&["u", "a", "b"]);
        let query = "pick".to_owned();
        let rows = visible_tree_rows(&tree, &state, TreeFilter::All, &query);
        let mut overlay = Overlay::Tree {
            tree,
            filter: TreeFilter::All,
            query,
            rows,
            selected: 1,
        };

        // Same-length replacement: navigation swapped the active tip b -> c.
        state = state_on(&["u", "a", "c"]);
        overlay.refresh_tree(&state);
        let Overlay::Tree { rows, selected, .. } = &overlay else {
            unreachable!()
        };
        assert_eq!(*selected, 1);
        let ids: Vec<_> = rows.iter().map(|r| r.entry_id.as_str()).collect();
        assert_eq!(ids, ["b", "c"]);
        assert!(!rows[0].on_active_branch);
        assert!(rows[1].is_active_leaf);
        // Branch jumps and fork/navigate targets read the stored (painted) rows.
        assert_eq!(rows[jump_branch(rows, 0, true)].entry_id, "c");

        // Without the query, expanded tool/text rows act on their real entry.
        let Overlay::Tree { tree, .. } = &overlay else {
            unreachable!()
        };
        let all = visible_tree_rows(tree, &state, TreeFilter::All, "");
        assert_eq!(all.len(), 6);
        assert!(all[1..4].iter().all(|r| r.entry_id == "a"));
    }
}
