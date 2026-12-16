//! Core UI state, `ChatEvent` reducer, fold/scroll geometry, and interactive
//! card drafts (`ask` questions, plan/mode reviews, subagent inspection).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Instant, SystemTime};

use axome_protocol::{
    axo::{AxoAccountUsage, AxoExtensions, AxoProvidersPayload},
    chat::{
        ChatAnswer, ChatAnswerValue, ChatAskBlock, ChatBlock, ChatChanges, ChatContextDetails,
        ChatDelta, ChatEntryBody, ChatEvent, ChatFileChange, ChatJobOutput, ChatLocalFiles,
        ChatModelCatalog, ChatNestedToolCall, ChatQuestions, ChatReview, ChatServiceTier,
        ChatState, ChatThinking,
    },
    folder::SavedProject,
    git::{GitBrief, GitWorktreeList},
    memory::{MemoryCaptureRun, MemoryStatus},
    nix_env::NixDetection,
    notes::Note,
    session::SessionIndexSnapshot,
    settings::{EffectiveSettings, EffectiveSettingsPayload},
};

/// `Alt+O` global fold cycle matching desktop Axome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FoldLevel {
    #[default]
    Folded,
    OpenSteps,
    OpenAll,
}

impl FoldLevel {
    pub fn cycle(self) -> Self {
        match self {
            Self::Folded => Self::OpenSteps,
            Self::OpenSteps => Self::OpenAll,
            Self::OpenAll => Self::Folded,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Folded => "folded",
            Self::OpenSteps => "steps open",
            Self::OpenAll => "all open",
        }
    }
}

/// Which surface currently owns keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Composer,
    Transcript,
    AskCard,
    ReviewCard,
    Drawer,
}

/// Right-rail / drawer inspector tabs matching desktop Axome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrawerKind {
    Plan,
    Changes,
    Subagents,
    Jobs,
    Session,
    Toolbox,
    Notes,
    Memory,
    Extensions,
}

impl DrawerKind {
    pub const ALL: [Self; 9] = [
        Self::Plan,
        Self::Changes,
        Self::Subagents,
        Self::Jobs,
        Self::Session,
        Self::Toolbox,
        Self::Notes,
        Self::Memory,
        Self::Extensions,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Plan => "Plan",
            Self::Changes => "Files",
            Self::Subagents => "Agents",
            Self::Jobs => "Jobs",
            Self::Session => "Session",
            Self::Toolbox => "Toolbox",
            Self::Notes => "Notes",
            Self::Memory => "Memory",
            Self::Extensions => "Exts",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|k| *k == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|k| *k == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Smooth webpage-style scroll state for the transcript viewport.
#[derive(Debug, Clone, Default)]
pub struct ScrollState {
    pub offset: usize,
    pub follow_bottom: bool,
    pub total_lines: usize,
    pub viewport_height: usize,
}

impl ScrollState {
    pub fn new_sticky() -> Self {
        Self {
            offset: 0,
            follow_bottom: true,
            total_lines: 0,
            viewport_height: 0,
        }
    }

    pub fn max_offset(&self) -> usize {
        self.total_lines.saturating_sub(self.viewport_height)
    }

    pub fn sync_bounds(&mut self, total_lines: usize, viewport_height: usize) {
        self.total_lines = total_lines;
        self.viewport_height = viewport_height;
        let max = self.max_offset();
        if self.follow_bottom || self.offset > max {
            self.offset = max;
        }
    }

    pub fn scroll_by(&mut self, delta: isize) {
        let max = self.max_offset();
        if delta < 0 {
            self.follow_bottom = false;
            self.offset = self.offset.saturating_sub(delta.unsigned_abs());
        } else {
            let next = self.offset.saturating_add(delta as usize).min(max);
            self.offset = next;
            if next >= max {
                self.follow_bottom = true;
            }
        }
    }

    pub fn scroll_to_top(&mut self) {
        self.follow_bottom = false;
        self.offset = 0;
    }

    pub fn scroll_to_bottom(&mut self) {
        self.follow_bottom = true;
        self.offset = self.max_offset();
    }

    /// Scrolls the viewport to a turn matching desktop Axome's navigation dots
    /// (`scrollToTurn`): aligns the turn's bottom to the bottom of the viewport
    /// so the whole turn (user message + reply) lands cleanly in view whether
    /// stepping up or down. If the turn is taller than the viewport, clamps so
    /// the turn's top (`line_start`, with the user message and action bar) stays
    /// visible at the top of the viewport.
    pub fn scroll_to_turn(&mut self, line_start: usize, line_end: usize) {
        let max = self.max_offset();
        let target = if self.viewport_height > 0 {
            line_end
                .saturating_sub(self.viewport_height)
                .min(line_start)
        } else {
            line_start
        };
        self.offset = target.min(max);
        self.follow_bottom = self.offset >= max;
    }
}

/// One inline `!cmd` / `!!cmd` local shell run displayed in the transcript.
#[derive(Debug, Clone)]
pub struct LocalShellRun {
    pub command: String,
    pub attach: bool,
    pub output: String,
    pub exit_code: Option<i32>,
    pub running: bool,
    pub collapsed: bool,
    pub duration_ms: u64,
}

/// Interactive region registered during transcript layout so mouse clicks work.
#[derive(Debug, Clone)]
pub struct ClickTarget {
    pub line_start: usize,
    pub line_end: usize,
    pub action: TranscriptAction,
}

#[derive(Debug, Clone)]
pub enum TranscriptAction {
    ToggleTurn(usize),
    ToggleStep(usize, usize),
    ToggleCall(String),
    ToggleChanges(String),
    ToggleShell(usize),
    CopyText { label: String, text: String },
    OpenChangeDiff { group_id: String, key: String },
    OpenChangesDrawer,
    OpenPlanDrawer,
    OpenToolboxDrawer,
    OpenSessions,
    OpenModels,
    ResumeSession(String),
    FocusAsk,
    FocusReview,
}

/// Human-readable display path for a [`ChatFileChange`], matching desktop Axome:
/// prefers `file.url` (e.g. `local://...`) when `session_id` itself wrote the latest
/// state, otherwise strips `folder` to a project-relative path.
pub fn change_display_path<'a>(
    file: &'a ChatFileChange,
    folder: &str,
    session_id: Option<&str>,
) -> &'a str {
    let own = file
        .after
        .as_ref()
        .or(file.before.as_ref())
        .zip(session_id)
        .is_some_and(|(blob, sid)| blob.session_id == sid);
    if own {
        if let Some(url) = file.url.as_deref() {
            return url;
        }
    }
    let root = folder.trim_end_matches('/');
    if !root.is_empty() {
        if let Some(rel) = file.path.strip_prefix(root) {
            if let Some(rel) = rel.strip_prefix('/') {
                return if rel.is_empty() { "." } else { rel };
            }
        }
    }
    &file.path
}

/// Draft state for answering a pending `ask` tool call.
#[derive(Debug, Clone)]
pub struct AskDraft {
    pub call_id: String,
    pub active_question: usize,
    pub option_cursor: usize,
    pub answers: HashMap<String, AskFieldAnswer>,
}

#[derive(Debug, Clone, Default)]
pub struct AskFieldAnswer {
    pub selected: Vec<String>,
    pub text: String,
    pub answered: bool,
}

impl AskDraft {
    pub fn from_questions(q: &ChatQuestions) -> Self {
        let mut answers = HashMap::new();
        for block in &q.blocks {
            match block {
                ChatAskBlock::Text { id, prefill, .. } => {
                    answers.insert(
                        id.clone(),
                        AskFieldAnswer {
                            selected: Vec::new(),
                            text: prefill.clone().unwrap_or_default(),
                            answered: false,
                        },
                    );
                }
                ChatAskBlock::Number { id, default, .. } => {
                    answers.insert(
                        id.clone(),
                        AskFieldAnswer {
                            selected: Vec::new(),
                            text: default.as_ref().map(|n| n.to_string()).unwrap_or_default(),
                            answered: false,
                        },
                    );
                }
                ChatAskBlock::Choice { id, .. } => {
                    answers.insert(id.clone(), AskFieldAnswer::default());
                }
                ChatAskBlock::Markdown { .. } => {}
            }
        }
        Self {
            call_id: q.call_id.clone(),
            active_question: 0,
            option_cursor: 0,
            answers,
        }
    }

    pub fn question_blocks(q: &ChatQuestions) -> Vec<&ChatAskBlock> {
        q.blocks
            .iter()
            .filter(|b| !matches!(b, ChatAskBlock::Markdown { .. }))
            .collect()
    }

    pub fn build_answers(&self, q: &ChatQuestions) -> Vec<ChatAnswer> {
        let mut out = Vec::new();
        for block in &q.blocks {
            match block {
                ChatAskBlock::Markdown { .. } => {}
                ChatAskBlock::Choice { id, multi, .. } => {
                    if let Some(ans) = self.answers.get(id) {
                        if !ans.selected.is_empty() {
                            let value = if *multi {
                                ChatAnswerValue::Many(ans.selected.clone())
                            } else {
                                ChatAnswerValue::Text(ans.selected[0].clone())
                            };
                            out.push(ChatAnswer {
                                id: id.clone(),
                                value: Some(value),
                                other: None,
                                note: None,
                            });
                        }
                    }
                }
                ChatAskBlock::Text { id, .. } => {
                    if let Some(ans) = self.answers.get(id) {
                        if !ans.text.is_empty() {
                            out.push(ChatAnswer {
                                id: id.clone(),
                                value: Some(ChatAnswerValue::Text(ans.text.clone())),
                                other: None,
                                note: None,
                            });
                        }
                    }
                }
                ChatAskBlock::Number { id, integer, .. } => {
                    if let Some(ans) = self.answers.get(id) {
                        let parsed = if *integer {
                            ans.text
                                .trim()
                                .parse::<i64>()
                                .ok()
                                .map(serde_json::Number::from)
                        } else {
                            ans.text
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .and_then(serde_json::Number::from_f64)
                        };
                        if let Some(num) = parsed {
                            out.push(ChatAnswer {
                                id: id.clone(),
                                value: Some(ChatAnswerValue::Number(num)),
                                other: None,
                                note: None,
                            });
                        }
                    }
                }
            }
        }
        out
    }
}

/// Draft state for reviewing a pending plan or reviewed mode result.
#[derive(Debug, Clone)]
pub struct ReviewDraft {
    pub call_id: String,
    pub is_plan: bool,
    pub save_as: String,
    pub feedback: String,
    pub editing_field: Option<ReviewField>,
    pub selected_action: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewField {
    SaveAs,
    Feedback,
}

impl ReviewDraft {
    pub fn from_review(review: &ChatReview) -> Self {
        let save_as = review
            .result
            .get("saveAs")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned();
        Self {
            call_id: review.call_id.clone(),
            is_plan: review.plan,
            save_as,
            feedback: String::new(),
            editing_field: None,
            selected_action: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlanTarget<S> {
    pub(crate) review_call: Option<S>,
    pub(crate) relative: Option<S>,
}

pub(crate) fn review_target(review: &ChatReview) -> Option<PlanTarget<&str>> {
    review.plan.then(|| PlanTarget {
        review_call: Some(review.call_id.as_str()),
        relative: review
            .result
            .get("file")
            .and_then(|file| file.as_str()?.strip_prefix("local://"))
            .filter(|relative| !relative.is_empty()),
    })
}

impl PlanTarget<&str> {
    pub(crate) fn into_owned(self) -> PlanTarget<String> {
        PlanTarget {
            review_call: self.review_call.map(str::to_owned),
            relative: self.relative.map(str::to_owned),
        }
    }
}

impl PlanTarget<String> {
    pub(crate) fn borrowed(&self) -> PlanTarget<&str> {
        PlanTarget {
            review_call: self.review_call.as_deref(),
            relative: self.relative.as_deref(),
        }
    }
}

pub(crate) struct PlanPreviewFile {
    pub(crate) path: PathBuf,
    pub(crate) stamp: (SystemTime, u64),
    pub(crate) text: String,
}

pub(crate) struct PlanPreview {
    pub(crate) target: PlanTarget<String>,
    pub(crate) checked_at: Instant,
    pub(crate) file: Option<PlanPreviewFile>,
}

/// State of the right-hand inspector drawer (resizable via keyboard or mouse drag).
#[derive(Debug, Clone)]
pub struct DrawerState {
    pub open: bool,
    pub active: DrawerKind,
    /// Width percentage of the terminal (22..=72).
    pub width_pct: u16,
    pub maximized: bool,
    pub dragging_divider: bool,
    pub scroll: usize,
    selected: Option<usize>,
    targets: Vec<(usize, DrawerTarget)>,
    body_height: usize,
    pub follow_selection: bool,
    pub diff_scroll: usize,
    pub child_scroll: usize,
    pub toolbox_tab: usize,
    pub files_tab: usize,
    pub active_diff: Option<crate::panels::SnapshotDiff>,
    pub active_job_id: Option<String>,
    pub active_job_output: Option<ChatJobOutput>,
    pub inspected_child_id: Option<String>,
    pub inspected_child_state: Option<ChatState>,
    /// Column spans of drawer tab buttons in screen coordinates for mouse clicking.
    pub tab_hitboxes: Vec<(usize, usize, DrawerKind)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrawerTarget {
    Edited(String),
    Local(String),
    Read(String),
    Child(String),
    Job(String),
    Note(String),
    Extension { folder: Option<String>, id: String },
}

impl DrawerState {
    pub fn selected(&self) -> Option<&DrawerTarget> {
        self.targets.get(self.selected?).map(|(_, target)| target)
    }

    pub fn selection_index(&self, targets: &[(usize, DrawerTarget)]) -> Option<usize> {
        let last = targets.len().checked_sub(1)?;
        let previous = self.selected();
        targets
            .iter()
            .position(|(_, target)| Some(target) == previous)
            .or_else(|| Some(self.selected.unwrap_or(0).min(last)))
    }

    pub fn reset_selection(&mut self) {
        self.targets.clear();
        self.selected = None;
        self.scroll = 0;
        self.follow_selection = false;
    }

    pub fn in_detail(&self) -> bool {
        match self.active {
            DrawerKind::Changes => self.active_diff.is_some(),
            DrawerKind::Subagents => self.inspected_child_state.is_some(),
            _ => false,
        }
    }

    pub fn current_scroll(&self) -> usize {
        match self.active {
            DrawerKind::Changes if self.active_diff.is_some() => self.diff_scroll,
            DrawerKind::Subagents if self.inspected_child_state.is_some() => self.child_scroll,
            _ => self.scroll,
        }
    }

    fn set_scroll(&mut self, scroll: usize) {
        match self.active {
            DrawerKind::Changes if self.active_diff.is_some() => self.diff_scroll = scroll,
            DrawerKind::Subagents if self.inspected_child_state.is_some() => {
                self.child_scroll = scroll
            }
            _ => self.scroll = scroll,
        }
    }

    pub fn scroll_by(&mut self, delta: isize) {
        self.follow_selection = false;
        self.set_scroll(self.current_scroll().saturating_add_signed(delta));
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.in_detail() || self.targets.is_empty() {
            self.scroll_by(delta * 2);
        } else {
            self.selected = Some(
                self.selected
                    .unwrap_or(0)
                    .saturating_add_signed(delta)
                    .min(self.targets.len() - 1),
            );
            self.follow_selection = true;
        }
    }

    pub fn select_body_row(&mut self, row: usize) -> bool {
        if row >= self.body_height {
            return false;
        }
        let Some(index) = self
            .targets
            .iter()
            .position(|(line, _)| *line == self.current_scroll() + row)
        else {
            return false;
        };
        self.selected = Some(index);
        true
    }

    pub fn install_layout(
        &mut self,
        mut layout: crate::panels::DrawerLayout,
        left: usize,
    ) -> Vec<ratatui::text::Line<'static>> {
        for (start, end, _) in &mut layout.tab_hitboxes {
            *start += left;
            *end += left;
        }
        self.tab_hitboxes = layout.tab_hitboxes;
        self.targets = layout.targets;
        self.selected = layout.selected;
        self.set_scroll(layout.scroll);
        self.follow_selection = false;
        self.body_height = layout.body_height;
        layout.rows
    }
}

impl Default for DrawerState {
    fn default() -> Self {
        Self {
            open: false,
            active: DrawerKind::Session,
            width_pct: 38,
            maximized: false,
            dragging_divider: false,
            scroll: 0,
            selected: None,
            targets: Vec::new(),
            body_height: 0,
            follow_selection: false,
            diff_scroll: 0,
            child_scroll: 0,
            toolbox_tab: 0,
            files_tab: 0,
            active_diff: None,
            active_job_id: None,
            active_job_output: None,
            inspected_child_id: None,
            inspected_child_state: None,
            tab_hitboxes: Vec::new(),
        }
    }
}

/// Selectable user turn anchor in the rendered transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnAnchor {
    pub turn_idx: usize,
    pub line_start: usize,
    pub line_end: usize,
    pub user_entry_id: String,
}

/// Clickable pill in the top header or bottom status footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderAction {
    Sessions,
    Models,
    Personas,
    Tiers,
    CycleEffort,
    ActiveMode,
    SessionDrawer,
    Providers,
    Nix,
    ScrollBottom,
    FocusComposer,
    Palette,
    ToggleDrawer,
}

/// Transient toast banner shown in the footer.
#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub is_error: bool,
    pub until: Instant,
}

/// Complete state of an interactive CLI session.
pub struct AppState {
    pub folder: String,
    pub chat: Option<ChatState>,
    pub catalog: Option<ChatModelCatalog>,
    pub settings: Option<EffectiveSettingsPayload>,
    pub sessions: Option<SessionIndexSnapshot>,
    pub saved_projects: Vec<SavedProject>,
    pub usage: BTreeMap<String, AxoAccountUsage>,
    pub providers: Option<AxoProvidersPayload>,
    pub extensions: Option<AxoExtensions>,
    pub memory_status: Option<MemoryStatus>,
    pub memory_bank: Option<String>,
    pub memory_captures: Vec<MemoryCaptureRun>,
    pub notes: Vec<Note>,
    pub shell_runs: Vec<LocalShellRun>,
    pub nix: Option<NixDetection>,
    pub git_brief: Option<GitBrief>,
    pub worktrees: Option<GitWorktreeList>,
    pub context_details: Option<ChatContextDetails>,
    pub local_files: Option<ChatLocalFiles>,
    pub changes: Option<ChatChanges>,
    pub(crate) plan_preview: Option<PlanPreview>,
    pub nested_calls: HashMap<String, Vec<ChatNestedToolCall>>,

    pub focus: Focus,
    pub fold_level: FoldLevel,
    pub toggled_turns: HashSet<usize>,
    pub toggled_steps: HashSet<(usize, usize)>,
    pub toggled_calls: HashSet<String>,
    pub toggled_changes: HashSet<String>,
    pub selected_turn: Option<String>,
    pub pending_scroll_to_selected: bool,
    pub turn_anchors: Vec<TurnAnchor>,
    pub click_targets: Vec<ClickTarget>,
    pub header_hitboxes: Vec<(usize, usize, HeaderAction)>,
    pub footer_hitboxes: Vec<(usize, usize, HeaderAction)>,
    pub scroll: ScrollState,
    pub drawer: DrawerState,

    pub ask_draft: Option<AskDraft>,
    pub review_draft: Option<ReviewDraft>,

    pub run_started_at: Option<Instant>,
    pub last_esc_at: Option<Instant>,
    pub tick: u64,
    pub toast: Option<Toast>,
    pub confirm_close_active: bool,
    pub show_images: bool,
    pub images_supported: bool,
    pub project_colors: bool,
}

impl AppState {
    pub fn new(folder: String) -> Self {
        Self {
            folder,
            chat: None,
            catalog: None,
            settings: None,
            sessions: None,
            saved_projects: Vec::new(),
            usage: BTreeMap::new(),
            providers: None,
            extensions: None,
            memory_status: None,
            memory_bank: None,
            memory_captures: Vec::new(),
            notes: Vec::new(),
            shell_runs: Vec::new(),
            nix: None,
            git_brief: None,
            worktrees: None,
            context_details: None,
            local_files: None,
            changes: None,
            plan_preview: None,
            nested_calls: HashMap::new(),
            focus: Focus::Composer,
            fold_level: FoldLevel::Folded,
            toggled_turns: HashSet::new(),
            toggled_steps: HashSet::new(),
            toggled_calls: HashSet::new(),
            toggled_changes: HashSet::new(),
            selected_turn: None,
            pending_scroll_to_selected: false,
            turn_anchors: Vec::new(),
            click_targets: Vec::new(),
            header_hitboxes: Vec::new(),
            footer_hitboxes: Vec::new(),
            scroll: ScrollState::new_sticky(),
            drawer: DrawerState::default(),
            ask_draft: None,
            review_draft: None,
            run_started_at: None,
            last_esc_at: None,
            tick: 0,
            toast: None,
            confirm_close_active: false,
            show_images: true,
            images_supported: false,
            project_colors: true,
        }
    }

    pub(crate) fn effective_settings(&self) -> &EffectiveSettings {
        static DEFAULTS: LazyLock<EffectiveSettings> = LazyLock::new(EffectiveSettings::default);
        self.settings
            .as_ref()
            .map_or_else(|| &*DEFAULTS, |payload| &payload.settings)
    }

    pub fn set_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            until: Instant::now() + std::time::Duration::from_secs(if is_error { 6 } else { 3 }),
        });
    }

    pub fn active_toast(&self) -> Option<&Toast> {
        self.toast.as_ref().filter(|t| t.until > Instant::now())
    }

    pub fn is_running(&self) -> bool {
        self.chat.as_ref().is_some_and(|c| c.live.running)
    }

    /// True when the active session is empty and showing the new-session welcome screen.
    pub fn is_new_session(&self) -> bool {
        self.chat.as_ref().is_some_and(|chat| {
            chat.streaming.is_none()
                && chat.live.tools.is_empty()
                && !chat.entries.iter().any(|e| {
                    matches!(
                        e.body,
                        axome_protocol::chat::ChatEntryBody::User { .. }
                            | axome_protocol::chat::ChatEntryBody::Assistant { .. }
                            | axome_protocol::chat::ChatEntryBody::Notice { .. }
                            | axome_protocol::chat::ChatEntryBody::Compaction { .. }
                            | axome_protocol::chat::ChatEntryBody::BranchSummary { .. }
                    )
                })
        })
    }

    pub fn has_active_background_work(&self) -> bool {
        self.chat
            .as_ref()
            .is_some_and(|c| c.live.running || c.live.jobs.iter().any(|j| j.status.is_active()))
    }

    pub fn session_id(&self) -> Option<&str> {
        self.chat.as_ref().map(|c| c.session_id.as_str())
    }

    /// The pending review owns its target, even if it has no usable file.
    pub(crate) fn plan_preview_target(&self) -> Option<PlanTarget<&str>> {
        let chat = self.chat.as_ref()?;
        if let Some(review) = chat.live.reviews.first() {
            return review_target(review);
        }
        let first = self
            .local_files
            .as_ref()?
            .files
            .iter()
            .find(|f| f.path.ends_with(".md"))?;
        Some(PlanTarget {
            review_call: None,
            relative: Some(first.path.as_str()),
        })
    }

    pub(crate) fn plan_preview_text(&self, target: PlanTarget<&str>) -> Option<&str> {
        let preview = self.plan_preview.as_ref()?;
        if preview.target.borrowed() != target {
            return None;
        }
        preview.file.as_ref().map(|file| file.text.as_str())
    }

    /// Installs an initialized attachment; job output watches belong to the old sink.
    pub(crate) fn install_chat(&mut self, state: Box<ChatState>) {
        self.reset_job_watch();
        self.apply_chat_event(ChatEvent::Snapshot { state });
    }

    pub(crate) fn close_chat(&mut self) {
        self.reset_session_state();
        self.chat = None;
    }

    pub(crate) fn close_child(&mut self) {
        self.drawer.inspected_child_id = None;
        self.drawer.inspected_child_state = None;
        self.drawer.child_scroll = 0;
    }

    fn reset_job_watch(&mut self) {
        self.drawer.active_job_id = None;
        self.drawer.active_job_output = None;
    }

    fn reset_branch_state(&mut self) {
        self.turn_anchors.clear();
        self.click_targets.clear();
        self.toggled_turns.clear();
        self.toggled_steps.clear();
        self.toggled_calls.clear();
        self.toggled_changes.clear();
        self.nested_calls.clear();
        self.context_details = None;
        self.changes = None;
        self.shell_runs.clear();
        self.drawer.active_diff = None;
        self.drawer.diff_scroll = 0;
    }

    fn reset_session_state(&mut self) {
        self.reset_branch_state();
        self.selected_turn = None;
        self.header_hitboxes.clear();
        self.footer_hitboxes.clear();
        self.scroll = ScrollState::new_sticky();
        self.run_started_at = None;
        self.last_esc_at = None;
        self.ask_draft = None;
        self.review_draft = None;
        self.local_files = None;
        self.plan_preview = None;
        self.memory_captures.clear();
        self.reset_job_watch();
        self.close_child();
        self.drawer.reset_selection();
        if matches!(
            self.focus,
            Focus::AskCard | Focus::ReviewCard | Focus::Transcript
        ) {
            self.focus = Focus::Composer;
        }
    }

    /// Applies one incoming [`ChatEvent`] to `self.chat` and synchronizes
    /// derived drafts (`ask_draft`, `review_draft`, run timer).
    pub fn apply_chat_event(&mut self, event: ChatEvent) {
        let sync_live = matches!(event, ChatEvent::Snapshot { .. } | ChatEvent::Live { .. });
        match event {
            ChatEvent::Snapshot { ref state } => {
                if self.session_id() == Some(state.session_id.as_str()) {
                    self.reset_branch_state();
                    if self.selected_turn.as_ref().is_some_and(|selected| {
                        !state.entries.iter().any(|entry| {
                            &entry.id == selected
                                && matches!(entry.body, ChatEntryBody::User { .. })
                        })
                    }) {
                        self.selected_turn = None;
                    }
                } else {
                    self.reset_session_state();
                }
                reduce_chat(&mut self.chat, event);
            }
            ChatEvent::Entry { .. } | ChatEvent::Live { .. } | ChatEvent::Delta { .. } => {
                reduce_chat(&mut self.chat, event);
            }
            ChatEvent::SessionTools { tools } => {
                if let Some(chat) = self.chat.as_mut() {
                    chat.session_tools = tools;
                }
            }
            ChatEvent::ExtensionCatalog {
                commands,
                tool_origins,
                diagnostics,
                toolbox,
            } => {
                if let Some(chat) = self.chat.as_mut() {
                    chat.commands = commands;
                    chat.tool_origins = tool_origins;
                    chat.extension_diagnostics = diagnostics;
                    chat.toolbox = toolbox;
                }
            }
            ChatEvent::Error { message } => {
                self.set_toast(format!("Chat error: {message}"), true);
            }
            // App handles terminal events together with dropping the subscription.
            ChatEvent::Closed { .. } => {}
            ChatEvent::Reconnecting => {
                self.set_toast("Reconnecting to session…", false);
            }
            ChatEvent::JobOutput {
                job_id,
                reset,
                output,
            } => {
                if self.drawer.active_job_id.as_deref() == Some(job_id.as_str()) {
                    if reset || self.drawer.active_job_output.is_none() {
                        self.drawer.active_job_output = Some(output);
                    } else if let Some(existing) = self.drawer.active_job_output.as_mut() {
                        existing.chunks.extend(output.chunks);
                        existing.capture_failed |= output.capture_failed;
                        existing.truncated |= output.truncated;
                        existing.done = output.done;
                    }
                }
            }
        }
        if sync_live {
            self.sync_run_timer(self.is_running());
            self.sync_pending_drafts();
        }
    }

    /// Applies an event to an inspected child subagent transcript in the drawer.
    pub fn apply_child_event(&mut self, event: ChatEvent) {
        match event {
            ChatEvent::Error { message } => {
                self.set_toast(format!("Child chat error: {message}"), true);
            }
            ChatEvent::Reconnecting => {
                self.set_toast("Reconnecting to child session…", false);
            }
            _ => reduce_chat(&mut self.drawer.inspected_child_state, event),
        }
    }

    fn sync_run_timer(&mut self, running: bool) {
        if running {
            if self.run_started_at.is_none() {
                self.run_started_at = Some(Instant::now());
            }
        } else {
            self.run_started_at = None;
        }
    }

    fn sync_pending_drafts(&mut self) {
        let Some(chat) = self.chat.as_ref() else {
            self.ask_draft = None;
            self.review_draft = None;
            return;
        };

        if let Some(first_q) = chat.live.questions.first() {
            if self
                .ask_draft
                .as_ref()
                .is_none_or(|d| d.call_id != first_q.call_id)
            {
                self.ask_draft = Some(AskDraft::from_questions(first_q));
            }
        } else {
            self.ask_draft = None;
            if self.focus == Focus::AskCard {
                self.focus = Focus::Composer;
            }
        }

        if let Some(first_r) = chat.live.reviews.first() {
            if self
                .review_draft
                .as_ref()
                .is_none_or(|d| d.call_id != first_r.call_id)
            {
                self.review_draft = Some(ReviewDraft::from_review(first_r));
            }
        } else {
            self.review_draft = None;
            if self.focus == Focus::ReviewCard {
                self.focus = Focus::Composer;
            }
        }
    }

    /// Pending setup differences shown in the bar above the composer.
    pub fn pending_setup_changes(&self) -> Vec<String> {
        let Some(chat) = self.chat.as_ref() else {
            return Vec::new();
        };
        let sel = &chat.live.selected;
        let base = if chat.live.running {
            (
                &chat.live.effective.agent,
                &chat.live.effective.mode,
                &chat.live.effective.model,
                chat.live.effective.thinking,
                chat.live.effective.applied_service_tier,
            )
        } else {
            // Compare against last assistant answer when idle.
            let last = chat.entries.iter().rev().find_map(|e| match &e.body {
                ChatEntryBody::Assistant {
                    model,
                    service_tier,
                    thinking,
                    setup,
                    ..
                } => Some((model, *service_tier, *thinking, setup.as_ref())),
                _ => None,
            });
            let Some((model, tier, thinking, setup)) = last else {
                return Vec::new();
            };
            let mut diffs = Vec::new();
            let last_agent = setup.and_then(|s| s.agent.as_deref());
            let last_mode = setup.and_then(|s| s.mode.as_deref());
            if sel.agent.as_deref() != last_agent {
                diffs.push(format!(
                    "persona: {} -> {}",
                    last_agent.unwrap_or("Default"),
                    sel.agent.as_deref().unwrap_or("Default")
                ));
            }
            if sel.mode.as_deref() != last_mode {
                diffs.push(format!(
                    "mode: {} -> {}",
                    last_mode.unwrap_or("none"),
                    sel.mode.as_deref().unwrap_or("none")
                ));
            }
            if sel.model.as_deref() != Some(model.as_str()) {
                if let Some(m) = sel.model.as_deref() {
                    diffs.push(format!("model: {m}"));
                }
            }
            if thinking.is_some_and(|t| t != sel.thinking) {
                diffs.push(format!("effort: {}", thinking_label(sel.thinking)));
            }
            if sel.applied_service_tier != tier {
                diffs.push(format!("tier: {}", tier_label(sel.applied_service_tier)));
            }
            return diffs;
        };

        let mut diffs = Vec::new();
        if &sel.agent != base.0 {
            diffs.push(format!(
                "persona: {}",
                sel.agent.as_deref().unwrap_or("Default")
            ));
        }
        if &sel.mode != base.1 {
            diffs.push(format!("mode: {}", sel.mode.as_deref().unwrap_or("none")));
        }
        if &sel.model != base.2 {
            if let Some(m) = sel.model.as_deref() {
                diffs.push(format!("model: {m}"));
            }
        }
        if sel.thinking != base.3 {
            diffs.push(format!("effort: {}", thinking_label(sel.thinking)));
        }
        if sel.applied_service_tier != base.4 {
            diffs.push(format!("tier: {}", tier_label(sel.applied_service_tier)));
        }
        diffs
    }

    /// Tightest subscription usage percentage across signed-in accounts.
    pub fn tightest_subscription_usage(&self) -> Option<(String, u8)> {
        let mut worst: Option<(String, u8)> = None;
        for (provider, acct) in &self.usage {
            for limit in &acct.limits {
                if let Some(used) = limit.used {
                    let pct = (used * 100.0).round().clamp(0.0, 100.0) as u8;
                    if worst.as_ref().is_none_or(|(_, w)| pct > *w) {
                        worst = Some((format!("{provider}:{}", limit.label), pct));
                    }
                }
            }
        }
        worst
    }
}

fn reduce_chat(chat: &mut Option<ChatState>, event: ChatEvent) {
    match event {
        ChatEvent::Snapshot { state } => {
            *chat = Some(*state);
        }
        ChatEvent::Entry { entry } => {
            if let Some(chat) = chat {
                if matches!(entry.body, ChatEntryBody::Assistant { .. }) {
                    chat.streaming = None;
                }
                chat.entries.push(entry);
            }
        }
        ChatEvent::Live { live } => {
            if let Some(chat) = chat {
                chat.live = *live;
            }
        }
        ChatEvent::Delta { delta } => {
            if let Some(chat) = chat {
                apply_delta(chat, delta);
            }
        }
        _ => {}
    }
}

pub fn apply_delta(chat: &mut ChatState, delta: ChatDelta) {
    match delta {
        ChatDelta::Start => {
            chat.streaming = Some(Vec::new());
        }
        ChatDelta::Text { index, text } => {
            let blocks = chat.streaming.get_or_insert_with(Vec::new);
            while blocks.len() <= index {
                blocks.push(ChatBlock::Text {
                    text: String::new(),
                });
            }
            if let ChatBlock::Text { text: existing } = &mut blocks[index] {
                existing.push_str(&text);
            } else {
                blocks[index] = ChatBlock::Text { text };
            }
        }
        ChatDelta::Thinking { index, text } => {
            let blocks = chat.streaming.get_or_insert_with(Vec::new);
            while blocks.len() <= index {
                blocks.push(ChatBlock::Thinking {
                    text: String::new(),
                    redacted: false,
                });
            }
            if let ChatBlock::Thinking { text: existing, .. } = &mut blocks[index] {
                existing.push_str(&text);
            } else {
                blocks[index] = ChatBlock::Thinking {
                    text,
                    redacted: false,
                };
            }
        }
        ChatDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            partial,
        } => {
            let blocks = chat.streaming.get_or_insert_with(Vec::new);
            while blocks.len() <= index {
                blocks.push(ChatBlock::Text {
                    text: String::new(),
                });
            }
            let prev_args = match blocks.get(index) {
                Some(ChatBlock::ToolCall { arguments, .. }) => arguments.clone(),
                _ => serde_json::Value::Null,
            };
            blocks[index] = ChatBlock::ToolCall {
                id,
                name,
                arguments: arguments.unwrap_or(prev_args),
                partial,
            };
        }
        ChatDelta::ToolOutput {
            call_id,
            content,
            details,
        } => {
            if let Some(tool) = chat.live.tools.iter_mut().find(|t| t.call_id == call_id) {
                tool.output = content;
                tool.details = details;
            }
        }
        ChatDelta::NestedProgress { progress } => {
            if let Some(slot) = chat
                .live
                .nested_calls
                .iter_mut()
                .find(|p| p.root_call_id == progress.root_call_id)
            {
                *slot = progress;
            } else {
                chat.live.nested_calls.push(progress);
            }
        }
    }
}

pub fn thinking_label(t: ChatThinking) -> &'static str {
    match t {
        ChatThinking::Off => "off",
        ChatThinking::Minimal => "minimal",
        ChatThinking::Low => "low",
        ChatThinking::Medium => "medium",
        ChatThinking::High => "high",
        ChatThinking::Xhigh => "xhigh",
        ChatThinking::Max => "max",
    }
}

pub fn tier_label(t: ChatServiceTier) -> &'static str {
    match t {
        ChatServiceTier::Standard => "standard",
        ChatServiceTier::Flex => "flex",
        ChatServiceTier::Fast => "fast",
        ChatServiceTier::Ultrafast => "ultrafast",
    }
}

#[cfg(test)]
pub(crate) fn test_chat() -> ChatState {
    use axome_protocol::chat::{ChatLive, ChatSetup, ChatStats, ChatUsage};

    let setup = ChatSetup {
        agent: None,
        mode: None,
        model: Some("test/m".into()),
        thinking: ChatThinking::Medium,
        service_tier: ChatServiceTier::Standard,
        applied_service_tier: ChatServiceTier::Standard,
    };
    ChatState {
        session_id: "s1".into(),
        entries: vec![],
        streaming: None,
        live: ChatLive {
            title: None,
            icon: None,
            running: true,
            auto_paused: false,
            maintenance: None,
            selected: setup.clone(),
            effective: setup,
            tools: vec![],
            nested_calls: vec![],
            queue: vec![],
            questions: vec![],
            retry: None,
            stats: ChatStats {
                context_tokens: 0,
                context_window: 0,
                context_trigger: None,
                context_reserve: None,
                usage: ChatUsage {
                    input: 0,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    total_tokens: 0,
                    cost: None,
                    cost_billed: false,
                },
                tree: None,
            },
            jobs: vec![],
            reviews: vec![],
            files_revision: 0,
        },
        commands: vec![],
        tool_origins: BTreeMap::new(),
        extension_diagnostics: vec![],
        session_tools: vec![],
        toolbox: Default::default(),
        read_only: false,
        is_child: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticky_scroll_pauses_on_scroll_up_and_resumes_at_bottom() {
        let mut s = ScrollState::new_sticky();
        s.sync_bounds(100, 20);
        assert_eq!(s.offset, 80);
        assert!(s.follow_bottom);

        s.scroll_by(-10);
        assert_eq!(s.offset, 70);
        assert!(!s.follow_bottom);

        // New lines arrive while scrolled up: reading position stays fixed.
        s.sync_bounds(120, 20);
        assert_eq!(s.offset, 70);
        assert!(!s.follow_bottom);

        // Scrolling back down to max re-engages sticky bottom follow.
        s.scroll_by(50);
        assert_eq!(s.offset, 100);
        assert!(s.follow_bottom);
    }

    fn review_branch() -> ChatState {
        let mut chat = test_chat();
        chat.entries.push(axome_protocol::chat::ChatEntry {
            id: "turn".into(),
            timestamp: String::new(),
            body: ChatEntryBody::User {
                parts: vec![],
                anchor: None,
                siblings: vec![],
                from: None,
                keywords: vec![],
            },
        });
        chat.live.reviews.push(ChatReview {
            call_id: "review".into(),
            mode: "plan".into(),
            result: serde_json::json!({ "file": "local://draft.md", "saveAs": "plan.md" }),
            plan: true,
        });
        chat
    }

    fn inspect_child_and_watch_job(state: &mut AppState) {
        let mut child = test_chat();
        child.session_id = "child".into();
        child.is_child = true;
        state.drawer.inspected_child_id = Some(child.session_id.clone());
        state.apply_child_event(ChatEvent::Snapshot {
            state: Box::new(child),
        });
        state.drawer.child_scroll = 4;
        state.drawer.active_job_id = Some("job".into());
        state.apply_chat_event(ChatEvent::JobOutput {
            job_id: "job".into(),
            reset: true,
            output: ChatJobOutput {
                chunks: vec![],
                capture_failed: true,
                truncated: false,
                done: false,
            },
        });
    }

    #[test]
    fn branch_snapshot_keeps_review_edits_and_prunes_only_invalid_turn_selection() {
        let mut state = AppState::new("project".into());
        let mut branch = review_branch();
        state.install_chat(Box::new(branch.clone()));
        state.review_draft.as_mut().unwrap().feedback = "use a smaller diff".into();
        state.selected_turn = Some("turn".into());
        state.toggled_turns.insert(0);
        inspect_child_and_watch_job(&mut state);

        state.apply_chat_event(ChatEvent::Snapshot {
            state: Box::new(branch.clone()),
        });
        assert_eq!(state.selected_turn.as_deref(), Some("turn"));
        assert!(state.toggled_turns.is_empty());
        assert_eq!(state.drawer.active_job_id.as_deref(), Some("job"));

        branch.entries.clear();
        state.apply_chat_event(ChatEvent::Snapshot {
            state: Box::new(branch),
        });
        assert!(state.selected_turn.is_none());
        assert_eq!(
            state.review_draft.as_ref().unwrap().feedback,
            "use a smaller diff"
        );
    }

    #[test]
    fn reattachment_resets_watch_and_new_session_drops_session_details() {
        let mut state = AppState::new("project".into());
        let mut chat = review_branch();
        state.install_chat(Box::new(chat.clone()));
        state.review_draft.as_mut().unwrap().feedback = "unsaved review".into();
        inspect_child_and_watch_job(&mut state);

        state.install_chat(Box::new(chat.clone()));
        assert!(state.drawer.active_job_id.is_none());
        assert!(state.drawer.active_job_output.is_none());
        assert_eq!(state.drawer.inspected_child_id.as_deref(), Some("child"));
        assert_eq!(
            state.review_draft.as_ref().unwrap().feedback,
            "unsaved review"
        );

        inspect_child_and_watch_job(&mut state);
        state.selected_turn = Some("turn".into());
        state.drawer.selected = Some(2);
        state.drawer.active_diff = Some(crate::panels::snapshot_diff(
            "old file".into(),
            &axome_protocol::git::DiffFileContent {
                old_content: None,
                new_content: None,
                binary: true,
            },
        ));
        state.drawer.open = true;
        state.drawer.width_pct = 50;
        state.focus = Focus::ReviewCard;
        chat.session_id = "s2".into();
        chat.live.running = false;
        state.install_chat(Box::new(chat));

        assert_eq!(state.session_id(), Some("s2"));
        assert!(state.selected_turn.is_none());
        assert!(state.run_started_at.is_none());
        assert!(state.review_draft.as_ref().unwrap().feedback.is_empty());
        assert_eq!(state.focus, Focus::Composer);
        assert!(state.drawer.active_job_id.is_none());
        assert!(state.drawer.active_job_output.is_none());
        assert!(state.drawer.inspected_child_id.is_none());
        assert!(state.drawer.inspected_child_state.is_none());
        assert!(state.drawer.active_diff.is_none());
        assert_eq!(state.drawer.child_scroll, 0);
        assert_eq!(state.drawer.selected, None);
        assert!(state.drawer.open);
        assert_eq!(state.drawer.width_pct, 50);
    }

    #[test]
    fn child_close_does_not_end_parent_attachment() {
        let mut state = AppState::new("project".into());
        state.install_chat(Box::new(review_branch()));
        inspect_child_and_watch_job(&mut state);

        state.apply_child_event(ChatEvent::Error {
            message: "temporary failure".into(),
        });
        assert!(state.drawer.inspected_child_state.is_some());
        state.close_child();
        assert!(state.drawer.inspected_child_state.is_none());
        assert_eq!(state.drawer.child_scroll, 0);
        assert_eq!(state.session_id(), Some("s1"));
        assert!(state.review_draft.is_some());
        assert_eq!(state.drawer.active_job_id.as_deref(), Some("job"));

        state.close_chat();
        assert!(state.session_id().is_none());
        assert!(state.review_draft.is_none());
        assert!(state.drawer.active_job_id.is_none());
    }

    #[test]
    fn delta_reducer_accumulates_text_thinking_and_tool_calls() {
        let mut chat = test_chat();

        apply_delta(&mut chat, ChatDelta::Start);
        apply_delta(
            &mut chat,
            ChatDelta::Thinking {
                index: 0,
                text: "plan ".into(),
            },
        );
        apply_delta(
            &mut chat,
            ChatDelta::Thinking {
                index: 0,
                text: "step".into(),
            },
        );
        apply_delta(
            &mut chat,
            ChatDelta::Text {
                index: 1,
                text: "Hello ".into(),
            },
        );
        apply_delta(
            &mut chat,
            ChatDelta::Text {
                index: 1,
                text: "world".into(),
            },
        );
        let blocks = chat.streaming.unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(
            blocks[0],
            ChatBlock::Thinking {
                text: "plan step".into(),
                redacted: false
            }
        );
        assert_eq!(
            blocks[1],
            ChatBlock::Text {
                text: "Hello world".into()
            }
        );
    }

    #[test]
    fn change_display_path_strips_project_root_and_scopes_urls() {
        use axome_protocol::{chat::ChatBlob, file_diff::GitStatus};

        let make = |path: &str, url: Option<&str>, blob_sid: Option<&str>| ChatFileChange {
            path: path.into(),
            key: "L29wYXF1ZS9rZXk".into(),
            url: url.map(Into::into),
            status: GitStatus::Modified,
            before: None,
            after: blob_sid.map(|sid| ChatBlob {
                session_id: sid.into(),
                sha: "abc".into(),
            }),
            binary: false,
            omitted: false,
            discontinuous: false,
            additions: Some(1),
            deletions: Some(0),
            observed: false,
            unfinished: false,
        };

        let repo_file = make("/repo/Nix/dot.nix/modules/settings.nix", None, Some("s1"));
        assert_eq!(
            change_display_path(&repo_file, "/repo/Nix/dot.nix", Some("s1")),
            "modules/settings.nix"
        );
        // Sibling directory with shared prefix must not be stripped.
        let sibling = make("/repo/Nix/dot.nix-bak/flake.lock", None, Some("s1"));
        assert_eq!(
            change_display_path(&sibling, "/repo/Nix/dot.nix", Some("s1")),
            "/repo/Nix/dot.nix-bak/flake.lock"
        );
        // Own-session URL wins; child-session URL falls back to path.
        let local_own = make(
            "/home/toph/.local/share/axome/local/plan.md",
            Some("local://plan.md"),
            Some("s1"),
        );
        assert_eq!(
            change_display_path(&local_own, "/repo/Nix/dot.nix", Some("s1")),
            "local://plan.md"
        );
        assert_eq!(
            change_display_path(&local_own, "/repo/Nix/dot.nix", Some("other")),
            "/home/toph/.local/share/axome/local/plan.md"
        );
    }

    #[test]
    fn scroll_to_turn_aligns_turn_bottom_like_desktop_nav_dots_and_clamps_tall_turns() {
        let mut s = ScrollState::new_sticky();
        s.sync_bounds(120, 30);

        // Normal turn (lines 40..54, 14 lines tall) aligns its bottom (54) to viewport bottom (24..54),
        // keeping the entire user message + reply in view whether stepping up or down.
        s.scroll_to_turn(40, 54);
        assert_eq!(s.offset, 24);
        assert!(!s.follow_bottom);

        // Stepping down to a later turn (lines 60..78) aligns its bottom (78) to viewport bottom (48..78),
        // rather than stopping at line 60 and hiding the message below the viewport.
        s.scroll_to_turn(60, 78);
        assert_eq!(s.offset, 48);
        assert!(!s.follow_bottom);

        // A turn taller than the viewport (lines 70..115, 45 lines > 30) clamps to its top (70)
        // so the selected user message and action bar stay visible.
        s.scroll_to_turn(70, 115);
        assert_eq!(s.offset, 70);

        // First turn near top (lines 0..10) clamps cleanly to 0.
        s.scroll_to_turn(0, 10);
        assert_eq!(s.offset, 0);

        // Last turn at the end (lines 105..120) reaches max_offset and re-engages follow_bottom.
        s.scroll_to_turn(105, 120);
        assert_eq!(s.offset, 90);
        assert!(s.follow_bottom);
    }
}
