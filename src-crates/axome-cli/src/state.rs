//! Core UI state, `ChatEvent` reducer, fold/scroll geometry, and interactive
//! card drafts (`ask` questions, plan/mode reviews, subagent inspection).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Instant, SystemTime};

use axome_protocol::{
    axo::{AxoAccountUsage, AxoExtensions, AxoProvidersPayload},
    chat::{
        ChatAnswer, ChatAnswerValue, ChatAskBlock, ChatBackend, ChatBlock, ChatCapabilities,
        ChatChanges, ChatContextDetails, ChatDelta, ChatEntryBody, ChatEvent, ChatFileChange,
        ChatJobOutput, ChatLive, ChatLocalFiles, ChatModel, ChatModelCatalog, ChatNestedToolCall,
        ChatPlanThen, ChatQuestions, ChatReview, ChatServiceTier, ChatState, ChatThinking,
    },
    git::{GitBrief, GitWorktreeList},
    memory::{MemoryCaptureRun, MemoryStatus},
    nix_env::NixDetection,
    notes::Note,
    session::ChatRow,
    settings::{EffectiveSettings, EffectiveSettingsPayload},
    share::{ArtifactApproveInput, ArtifactExpiry, ChatArtifactApproval},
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
    ArtifactCard,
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
    FocusArtifact,
}

/// Human-readable display path for a [`ChatFileChange`], matching desktop Axome:
/// prefers `file.url` (e.g. `local://...`) when `session_id` itself wrote the latest
/// state, otherwise strips `folder` to a folder-relative path.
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

/// Draft state for reviewing a pending artifact publish approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactApprovalDraft {
    pub call_id: String,
    pub custom_slug: String,
    pub expiry: ArtifactExpiry,
    pub auto_approve: bool,
    pub editing_slug: bool,
    pub can_customize_slug: bool,
    pub allow_auto_approve: bool,
}

impl ArtifactApprovalDraft {
    pub const EXPIRIES: [ArtifactExpiry; 5] = [
        ArtifactExpiry::Hours24,
        ArtifactExpiry::Days7,
        ArtifactExpiry::Days30,
        ArtifactExpiry::Days90,
        ArtifactExpiry::Never,
    ];

    pub fn from_approval(approval: &ChatArtifactApproval) -> Self {
        Self {
            call_id: approval.call_id.clone(),
            custom_slug: String::new(),
            expiry: approval.default_expiry,
            auto_approve: approval.allow_auto_approve && approval.auto_approve_default,
            editing_slug: false,
            can_customize_slug: approval.existing_id.is_none(),
            allow_auto_approve: approval.allow_auto_approve,
        }
    }

    pub fn cycle_expiry(&mut self, delta: isize) {
        let len = Self::EXPIRIES.len() as isize;
        let idx = Self::EXPIRIES
            .iter()
            .position(|e| *e == self.expiry)
            .unwrap_or(0) as isize;
        self.expiry = Self::EXPIRIES[(idx + delta).rem_euclid(len) as usize];
    }

    pub fn expiry_label(expiry: ArtifactExpiry) -> &'static str {
        match expiry {
            ArtifactExpiry::Hours24 => "24h",
            ArtifactExpiry::Days7 => "7d",
            ArtifactExpiry::Days30 => "30d",
            ArtifactExpiry::Days90 => "90d",
            ArtifactExpiry::Never => "Never",
        }
    }

    pub fn to_input(&self) -> ArtifactApproveInput {
        let custom_slug = if self.can_customize_slug {
            let trimmed = self.custom_slug.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        } else {
            None
        };
        ArtifactApproveInput {
            custom_slug,
            expiry: self.expiry,
            password: None,
            auto_approve: self.allow_auto_approve && self.auto_approve,
        }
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
    /// Index into [`ReviewDraft::actions`].
    pub selected_action: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewField {
    SaveAs,
    Feedback,
}

/// One choice on a review card. The card renders, cycles and dispatches
/// from the same ordered slice, so labels and behavior cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewAction {
    /// Accept the plan through one `chat_accept_plan` request.
    AcceptPlan(PlanAccept),
    /// Send feedback asking for a revised plan or result.
    Revise,
    /// Accept a reviewed mode result.
    AcceptResult,
    /// Dismiss a reviewed mode result.
    Dismiss,
}

/// What follows a plan acceptance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanAccept {
    /// Keep working in this run.
    Work,
    /// Compact the session, then implement.
    CompactWork,
    /// Save, then implement from a new session (only after a successful save).
    WorkInNewSession,
    /// Save without implementing.
    SaveOnly,
}

impl PlanAccept {
    pub fn then(self) -> ChatPlanThen {
        match self {
            Self::Work => ChatPlanThen::Work,
            Self::CompactWork => ChatPlanThen::CompactWork,
            Self::WorkInNewSession | Self::SaveOnly => ChatPlanThen::Save,
        }
    }
}

impl ReviewAction {
    pub const PLAN: &[Self] = &[
        Self::AcceptPlan(PlanAccept::Work),
        Self::AcceptPlan(PlanAccept::CompactWork),
        Self::AcceptPlan(PlanAccept::WorkInNewSession),
        Self::AcceptPlan(PlanAccept::SaveOnly),
        Self::Revise,
    ];
    pub const RESULT: &[Self] = &[Self::AcceptResult, Self::Revise, Self::Dismiss];

    pub fn label(self) -> &'static str {
        match self {
            Self::AcceptPlan(PlanAccept::Work) => "Work",
            Self::AcceptPlan(PlanAccept::CompactWork) => "Compact & Work",
            Self::AcceptPlan(PlanAccept::WorkInNewSession) => "Work in New Session",
            Self::AcceptPlan(PlanAccept::SaveOnly) => "Save Only",
            Self::Revise => "Request Changes",
            Self::AcceptResult => "Accept",
            Self::Dismiss => "Dismiss",
        }
    }
}

impl ReviewDraft {
    /// Ordered choices for this review: five for plans, three for results.
    pub fn actions(&self) -> &'static [ReviewAction] {
        if self.is_plan {
            ReviewAction::PLAN
        } else {
            ReviewAction::RESULT
        }
    }

    pub fn selected(&self) -> Option<ReviewAction> {
        self.actions().get(self.selected_action).copied()
    }

    /// Moves the selection by `delta`, wrapping at either end.
    pub fn cycle(&mut self, delta: isize) {
        let len = self.actions().len() as isize;
        self.selected_action = (self.selected_action as isize + delta).rem_euclid(len) as usize;
    }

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

/// The label a chat row shows: its title, else the first line of its last
/// message, else "Untitled Chat".
pub(crate) fn chat_title(row: &ChatRow) -> &str {
    fn first_line(text: &str) -> Option<&str> {
        text.lines().map(str::trim).find(|line| !line.is_empty())
    }
    row.title
        .as_deref()
        .and_then(first_line)
        .or_else(|| row.last_message.as_ref().and_then(|m| first_line(&m.text)))
        .unwrap_or("Untitled Chat")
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
    pub job_watch: Option<JobWatch>,
    pub inspected_child_state: Option<ChatState>,
    /// Column spans of drawer tab buttons in screen coordinates for mouse clicking.
    pub tab_hitboxes: Vec<(usize, usize, DrawerKind)>,
}

/// Advertised Jobs drawer tail: decoded UTF-8 bytes retained per watched job.
pub const JOB_OUTPUT_TAIL: usize = 128 * 1024;

/// The background job the Jobs drawer streams; a successful watch may have no output yet.
#[derive(Debug, Clone)]
pub struct JobWatch {
    pub id: String,
    pub output: Option<ChatJobOutput>,
    retained: usize,
}

impl JobWatch {
    pub fn new(id: String) -> Self {
        Self {
            id,
            output: None,
            retained: 0,
        }
    }

    /// Replaces the output on `reset` (or first output), otherwise appends the delta
    /// keeping capture/truncation flags sticky and the latest `done`; then keeps the tail.
    pub fn merge(&mut self, reset: bool, output: ChatJobOutput) {
        let added: usize = output.chunks.iter().map(|chunk| chunk.text.len()).sum();
        match self.output.as_mut() {
            Some(existing) if !reset => {
                existing.chunks.extend(output.chunks);
                existing.capture_failed |= output.capture_failed;
                existing.truncated |= output.truncated;
                existing.done = output.done;
                self.retained += added;
            }
            _ => {
                self.output = Some(output);
                self.retained = added;
            }
        }
        if self.retained > JOB_OUTPUT_TAIL {
            if let Some(output) = self.output.as_mut() {
                self.retained -= keep_tail(output, self.retained - JOB_OUTPUT_TAIL);
            }
        }
    }
}

/// Drops `excess` bytes from the head: oldest whole chunks first, then the next
/// chunk's head up to the following scalar boundary. Returns the bytes removed.
// ponytail: a partial head cut moves the rest of that chunk; fine for host-sized chunks.
fn keep_tail(output: &mut ChatJobOutput, mut excess: usize) -> usize {
    let mut removed = 0;
    let whole = output
        .chunks
        .iter()
        .take_while(|chunk| {
            let fits = chunk.text.len() <= excess;
            if fits {
                excess -= chunk.text.len();
                removed += chunk.text.len();
            }
            fits
        })
        .count();
    output.chunks.drain(..whole);
    if excess > 0 {
        if let Some(head) = output.chunks.first_mut() {
            let cut = head.text.ceil_char_boundary(excess);
            head.text.drain(..cut);
            removed += cut;
            if head.text.is_empty() {
                output.chunks.remove(0);
            }
        }
    }
    output.truncated = true;
    removed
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
    pub(crate) fn visible(&self) -> Option<DrawerKind> {
        self.open.then_some(self.active)
    }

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
            job_watch: None,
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
    /// Every chat on this machine, as the service lists them; see [`Self::folder_chats`].
    pub chats: Vec<ChatRow>,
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
    pub artifact_draft: Option<ArtifactApprovalDraft>,

    pub run_started_at: Option<Instant>,
    pub last_esc_at: Option<Instant>,
    pub tick: u64,
    pub toast: Option<Toast>,
    pub show_images: bool,
    pub images_supported: bool,
    pub folder_colors: bool,
}

impl AppState {
    pub fn new(folder: String) -> Self {
        Self {
            folder,
            chat: None,
            catalog: None,
            settings: None,
            chats: Vec::new(),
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
            artifact_draft: None,
            run_started_at: None,
            last_esc_at: None,
            tick: 0,
            toast: None,
            show_images: true,
            images_supported: false,
            folder_colors: true,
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
                    )
                })
        })
    }

    pub fn session_id(&self) -> Option<&str> {
        self.chat.as_ref().map(|c| c.session_id.as_str())
    }

    pub fn capabilities(&self) -> ChatCapabilities {
        self.chat
            .as_ref()
            .map_or_else(ChatCapabilities::default, |c| c.capabilities)
    }

    pub(crate) fn can_fork(&self) -> bool {
        let caps = self.capabilities();
        caps.can_fork_leaf || caps.can_fork_at_entry
    }

    pub(crate) fn fork_block_reason(&self, entry_id: Option<&str>) -> Option<&'static str> {
        let Some(chat) = self.chat.as_ref() else {
            return Some("Forking is not supported by this session.");
        };
        let caps = chat.capabilities;
        let allowed = match entry_id {
            Some(id) => {
                let is_leaf = chat
                    .entries
                    .iter()
                    .position(|e| e.id == id)
                    .is_some_and(|idx| {
                        !matches!(chat.entries[idx].body, ChatEntryBody::User { .. })
                            && !chat.entries[idx + 1..]
                                .iter()
                                .any(|e| is_conversational_entry(&e.body))
                    });
                caps.can_fork_at_entry || (is_leaf && caps.can_fork_leaf)
            }
            None => caps.can_fork_leaf || caps.can_fork_at_entry,
        };
        if !allowed {
            return Some("Forking is not supported by this session.");
        }
        if !caps.can_fork_while_running && chat.live.running {
            return Some("Wait for the current run to finish before forking.");
        }
        None
    }

    pub(crate) fn latest_fork_target(&self) -> Option<String> {
        let chat = self.chat.as_ref()?;
        let caps = chat.capabilities;
        if caps.can_fork_at_entry {
            chat.entries
                .iter()
                .rev()
                .find(|e| matches!(e.body, ChatEntryBody::User { .. }))
                .map(|e| e.id.clone())
        } else if caps.can_fork_leaf {
            chat.entries
                .iter()
                .rev()
                .find(|e| is_conversational_entry(&e.body))
                .filter(|e| !matches!(e.body, ChatEntryBody::User { .. }))
                .map(|e| e.id.clone())
        } else {
            None
        }
    }

    /// Guards a UI action on a session capability, toasting `what` when the session lacks it.
    pub fn require(&mut self, cap: impl Fn(ChatCapabilities) -> bool, what: &str) -> bool {
        let supported = cap(self.capabilities());
        if !supported {
            self.set_toast(format!("{what} is not supported by this session."), true);
        }
        supported
    }

    /// The one model list: the folder catalog, then any rows only the attached
    /// driver session advertises.
    pub fn models(&self) -> impl Iterator<Item = &ChatModel> {
        let catalog = self.catalog.iter().flat_map(|c| &c.models);
        let live = self
            .chat
            .iter()
            .flat_map(|c| &c.live.available_models)
            .filter(move |m| {
                !self
                    .catalog
                    .iter()
                    .flat_map(|c| &c.models)
                    .any(|known| known.selector == m.selector)
            });
        catalog.chain(live)
    }

    pub fn model_info(&self, selector: &str) -> Option<&ChatModel> {
        self.models().find(|m| m.selector == selector)
    }

    pub fn selected_model(&self) -> Option<&str> {
        self.chat.as_ref()?.live.selected.model.as_deref()
    }

    /// Thinking levels for `selector`: the live levels when it is the selected
    /// model, else the catalog row's.
    pub fn thinking_levels(&self, selector: &str) -> &[ChatThinking] {
        match self.chat.as_ref() {
            Some(chat) if self.selected_model() == Some(selector) => &chat.live.available_thinking,
            _ => self.model_info(selector).map_or(&[], |m| &m.thinking),
        }
    }

    /// Whether `model` lives on another backend than the attached session (display only;
    /// the server routes the switch).
    pub fn crosses_backend(&self, model: &ChatModel) -> bool {
        let Some(chat) = self.chat.as_ref() else {
            return false;
        };
        match (&chat.backend, &model.backend) {
            (ChatBackend::Driver { driver: a }, ChatBackend::Driver { driver: b }) => a != b,
            (ChatBackend::Driver { .. }, _) | (_, ChatBackend::Driver { .. }) => true,
            _ => false,
        }
    }

    /// Whether service tier controls should be shown for the active session and model.
    pub fn show_tiers(&self) -> bool {
        if !self.capabilities().can_switch_tier {
            return false;
        }
        match self.selected_model().and_then(|sel| self.model_info(sel)) {
            Some(model) => !model.service_tiers.is_empty(),
            None => true,
        }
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

    /// The chats in the current folder, newest first.
    pub(crate) fn folder_chats(&self) -> impl Iterator<Item = &ChatRow> {
        crate::launch::folder_chats(&self.chats, &self.folder)
    }

    pub(crate) fn close_chat(&mut self) {
        self.reset_session_state();
        self.chat = None;
    }

    pub(crate) fn close_child(&mut self) {
        self.drawer.inspected_child_state = None;
        self.drawer.child_scroll = 0;
    }

    fn reset_job_watch(&mut self) {
        self.drawer.job_watch = None;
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
        self.artifact_draft = None;
        self.local_files = None;
        self.plan_preview = None;
        self.memory_captures.clear();
        self.reset_job_watch();
        self.close_child();
        self.drawer.reset_selection();
        if matches!(
            self.focus,
            Focus::AskCard | Focus::ReviewCard | Focus::ArtifactCard | Focus::Transcript
        ) {
            self.focus = Focus::Composer;
        }
    }

    /// Applies one incoming [`ChatEvent`] to `self.chat`, synchronizes derived
    /// drafts (`ask_draft`, `review_draft`, `artifact_draft`, run timer) and reports what it replaced.
    pub(crate) fn apply_chat_event(&mut self, event: ChatEvent) -> ChatInvalidation {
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
            }
            ChatEvent::Error { ref message } => {
                self.set_toast(format!("Chat error: {message}"), true);
            }
            ChatEvent::Reconnecting => {
                self.set_toast("Reconnecting to session…", false);
            }
            ChatEvent::BackendChanged { .. } => {
                self.context_details = None;
            }
            ChatEvent::SelectionKept { ref reason, .. } => {
                self.set_toast(reason.clone(), false);
            }
            ChatEvent::JobOutput {
                job_id,
                reset,
                output,
            } => {
                if let Some(watch) = self.drawer.job_watch.as_mut().filter(|w| w.id == job_id) {
                    watch.merge(reset, output);
                }
                return ChatInvalidation::default();
            }
            // App handles terminal events together with dropping the subscription.
            _ => {}
        }
        let changed = reduce_chat(&mut self.chat, event);
        if sync_live {
            self.sync_run_timer(self.is_running());
            self.sync_pending_drafts();
        }
        changed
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
            _ => {
                reduce_chat(&mut self.drawer.inspected_child_state, event);
            }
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
            self.artifact_draft = None;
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

        if let Some(first_a) = chat.live.artifact_approvals.first() {
            if self
                .artifact_draft
                .as_ref()
                .is_none_or(|d| d.call_id != first_a.call_id)
            {
                self.artifact_draft = Some(ArtifactApprovalDraft::from_approval(first_a));
            }
        } else {
            self.artifact_draft = None;
            if self.focus == Focus::ArtifactCard {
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
            if let Some(selected_thinking) = sel.thinking {
                if thinking.is_some_and(|t| t != selected_thinking) {
                    diffs.push(format!("effort: {}", thinking_label(selected_thinking)));
                }
            }
            if let Some(selected_tier) = sel.applied_service_tier {
                if selected_tier != tier {
                    diffs.push(format!("tier: {}", tier_label(selected_tier)));
                }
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
            if let Some(selected_thinking) = sel.thinking {
                diffs.push(format!("effort: {}", thinking_label(selected_thinking)));
            }
        }
        if sel.applied_service_tier != base.4 {
            if let Some(selected_tier) = sel.applied_service_tier {
                diffs.push(format!("tier: {}", tier_label(selected_tier)));
            }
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

/// What replacing one session's live state invalidated, for App-owned reads and effects.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChatInvalidation {
    /// A snapshot replaced the transcript (branch navigation or reattachment).
    pub(crate) branch: bool,
    pub(crate) files: bool,
    /// The first review's plan target changed.
    pub(crate) review: bool,
    /// The first review went from present to absent, plan or not.
    pub(crate) review_dismissed: bool,
    pub(crate) title: bool,
    /// The session's backend or capabilities changed in place.
    pub(crate) backend: bool,
}

impl ChatInvalidation {
    fn between(old: &ChatLive, new: &ChatLive) -> Self {
        let (old_review, new_review) = (old.reviews.first(), new.reviews.first());
        Self {
            branch: false,
            files: old.files_revision != new.files_revision,
            review: old_review.and_then(review_target) != new_review.and_then(review_target),
            review_dismissed: old_review.is_some() && new_review.is_none(),
            title: old.title != new.title,
            backend: false,
        }
    }
}

/// Mirrors one event into a root or child chat; drafts, toasts and jobs stay with the caller.
fn reduce_chat(chat: &mut Option<ChatState>, event: ChatEvent) -> ChatInvalidation {
    match event {
        ChatEvent::Snapshot { state } => {
            let changed = chat
                .as_ref()
                .map(|old| ChatInvalidation::between(&old.live, &state.live))
                .unwrap_or_default();
            *chat = Some(*state);
            return ChatInvalidation {
                branch: true,
                ..changed
            };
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
                let changed = ChatInvalidation::between(&chat.live, &live);
                chat.live = *live;
                return changed;
            }
        }
        ChatEvent::Delta { delta } => {
            if let Some(chat) = chat {
                apply_delta(chat, delta);
            }
        }
        ChatEvent::SessionTools { tools } => {
            if let Some(chat) = chat {
                chat.session_tools = tools;
            }
        }
        ChatEvent::ExtensionCatalog {
            commands,
            tool_origins,
            diagnostics,
            toolbox,
        } => {
            if let Some(chat) = chat {
                chat.commands = commands;
                chat.tool_origins = tool_origins;
                chat.extension_diagnostics = diagnostics;
                chat.toolbox = toolbox;
            }
        }
        ChatEvent::BackendChanged {
            backend,
            capabilities,
        } => {
            if let Some(chat) = chat {
                chat.backend = backend;
                chat.capabilities = capabilities;
            }
            return ChatInvalidation {
                backend: true,
                ..Default::default()
            };
        }
        ChatEvent::Error { .. }
        | ChatEvent::Closed { .. }
        | ChatEvent::Reconnecting
        | ChatEvent::JobOutput { .. }
        | ChatEvent::SelectionKept { .. } => {}
    }
    ChatInvalidation::default()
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
            let arguments = match (arguments, &mut blocks[index]) {
                (Some(arguments), _) => arguments,
                (None, ChatBlock::ToolCall { arguments, .. }) => std::mem::take(arguments),
                (None, _) => serde_json::Value::Null,
            };
            blocks[index] = ChatBlock::ToolCall {
                id,
                name,
                arguments,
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

pub fn backend_label(backend: &ChatBackend) -> &str {
    match backend {
        ChatBackend::Native => "native",
        ChatBackend::Driven => "driven",
        ChatBackend::Driver { driver } => driver.as_str(),
    }
}

fn is_conversational_entry(body: &ChatEntryBody) -> bool {
    matches!(
        body,
        ChatEntryBody::User { .. }
            | ChatEntryBody::Assistant { .. }
            | ChatEntryBody::Compaction { .. }
            | ChatEntryBody::BackendChange { .. }
    )
}

#[cfg(test)]
pub(crate) fn test_chat() -> ChatState {
    use axome_protocol::chat::{ChatLive, ChatSetup, ChatStats, ChatUsage};

    let setup = ChatSetup {
        agent: None,
        mode: None,
        model: Some("test/m".into()),
        thinking: Some(ChatThinking::Medium),
        service_tier: Some(ChatServiceTier::Standard),
        applied_service_tier: Some(ChatServiceTier::Standard),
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
            artifact_approvals: vec![],
            files_revision: 0,
            available_models: vec![],
            available_thinking: vec![ChatThinking::Medium],
        },
        commands: vec![],
        tool_origins: BTreeMap::new(),
        extension_diagnostics: vec![],
        session_tools: vec![],
        toolbox: Default::default(),
        read_only: false,
        blocked: None,
        is_child: false,
        root_session_id: None,
        child_meta: None,
        backend: axome_protocol::chat::ChatBackend::Native,
        capabilities: axome_protocol::chat::ChatCapabilities {
            can_compact: true,
            can_shake: true,
            can_navigate: true,
            can_fork_leaf: true,
            can_fork_at_entry: true,
            can_fork_while_running: true,
            can_switch_model: true,
            can_switch_thinking: true,
            can_switch_tier: true,
            can_side: true,
            can_steer_mid_turn: false,
        },
    }
}

#[cfg(test)]
pub(crate) fn test_artifact_approval(call_id: &str) -> ChatArtifactApproval {
    use axome_protocol::share::{ArtifactAuditReport, ArtifactCsp};

    ChatArtifactApproval {
        call_id: call_id.into(),
        host_id: "h1".into(),
        host_name: "Personal".into(),
        base_domain: "share.example".into(),
        existing_id: None,
        next_version: 1,
        title: "Report".into(),
        suggested_random_id: "abc123".into(),
        default_expiry: ArtifactExpiry::Days30,
        csp: ArtifactCsp::SelfContained,
        spa_fallback: false,
        files: vec![],
        total_bytes: 0,
        audit: ArtifactAuditReport::default(),
        allow_auto_approve: false,
        auto_approve_default: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::chat::{ChatOutputChunk, ChatOutputStream};

    #[test]
    fn review_cards_render_cycle_and_dispatch_from_one_ordered_list() {
        let rows = |actions: &[ReviewAction]| -> Vec<(&str, Option<ChatPlanThen>)> {
            actions
                .iter()
                .map(|a| match a {
                    ReviewAction::AcceptPlan(accept) => (a.label(), Some(accept.then())),
                    _ => (a.label(), None),
                })
                .collect()
        };
        assert_eq!(
            rows(ReviewAction::PLAN),
            [
                ("Work", Some(ChatPlanThen::Work)),
                ("Compact & Work", Some(ChatPlanThen::CompactWork)),
                ("Work in New Session", Some(ChatPlanThen::Save)),
                ("Save Only", Some(ChatPlanThen::Save)),
                ("Request Changes", None),
            ]
        );
        assert_eq!(
            ReviewAction::RESULT,
            [
                ReviewAction::AcceptResult,
                ReviewAction::Revise,
                ReviewAction::Dismiss
            ]
        );

        let mut draft = ReviewDraft {
            call_id: "c".into(),
            is_plan: false,
            save_as: String::new(),
            feedback: String::new(),
            editing_field: None,
            selected_action: 0,
        };
        draft.cycle(-1);
        assert_eq!(draft.selected(), Some(ReviewAction::Dismiss));
        draft.cycle(1);
        assert_eq!(draft.selected(), Some(ReviewAction::AcceptResult));
        draft.is_plan = true;
        draft.cycle(-1);
        assert_eq!(draft.selected(), Some(ReviewAction::Revise));
        draft.cycle(-1);
        assert_eq!(
            draft.selected(),
            Some(ReviewAction::AcceptPlan(PlanAccept::SaveOnly))
        );
    }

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
                request_id: None,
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
        state.apply_child_event(ChatEvent::Snapshot {
            state: Box::new(child),
        });
        state.drawer.child_scroll = 4;
        state.drawer.job_watch = Some(JobWatch::new("job".into()));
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

    fn inspected_child(state: &AppState) -> Option<(&str, usize)> {
        let child = state.drawer.inspected_child_state.as_ref()?;
        Some((child.session_id.as_str(), state.drawer.child_scroll))
    }

    /// Watched job id and whether its output (if any) recorded a capture failure.
    fn watched_job(state: &AppState) -> Option<(&str, Option<bool>)> {
        let watch = state.drawer.job_watch.as_ref()?;
        Some((
            watch.id.as_str(),
            watch.output.as_ref().map(|out| out.capture_failed),
        ))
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
        assert_eq!(watched_job(&state), Some(("job", Some(true))));
        assert_eq!(inspected_child(&state), Some(("child", 4)));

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
        assert_eq!(watched_job(&state), None);
        assert_eq!(inspected_child(&state), Some(("child", 4)));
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
        assert_eq!(watched_job(&state), None);
        assert_eq!(inspected_child(&state), None);
        assert_eq!(state.drawer.child_scroll, 0);
        assert!(state.drawer.active_diff.is_none());
        assert_eq!(state.drawer.selected, None);
        assert!(state.drawer.open);
        assert_eq!(state.drawer.width_pct, 50);
    }

    #[test]
    fn child_close_does_not_end_parent_attachment() {
        let mut state = AppState::new("project".into());
        state.install_chat(Box::new(review_branch()));
        inspect_child_and_watch_job(&mut state);

        // Hiding the drawer keeps mirroring the inspected child.
        state.drawer.open = false;
        state.apply_child_event(ChatEvent::Error {
            message: "temporary failure".into(),
        });
        let mut live = state
            .drawer
            .inspected_child_state
            .as_ref()
            .unwrap()
            .live
            .clone();
        live.running = true;
        state.apply_child_event(ChatEvent::Live {
            live: Box::new(live),
        });
        assert_eq!(inspected_child(&state), Some(("child", 4)));
        assert!(
            state
                .drawer
                .inspected_child_state
                .as_ref()
                .unwrap()
                .live
                .running
        );
        state.close_child();
        assert_eq!(inspected_child(&state), None);
        assert_eq!(state.drawer.child_scroll, 0);
        assert_eq!(state.session_id(), Some("s1"));
        assert!(state.review_draft.is_some());
        assert_eq!(watched_job(&state), Some(("job", Some(true))));

        inspect_child_and_watch_job(&mut state);
        state.close_chat();
        assert!(state.session_id().is_none());
        assert!(state.review_draft.is_none());
        assert_eq!(watched_job(&state), None);
        assert_eq!(inspected_child(&state), None);
    }

    fn job_output(chunks: &[(ChatOutputStream, &str)], done: bool) -> ChatJobOutput {
        ChatJobOutput {
            chunks: chunks
                .iter()
                .map(|(stream, text)| ChatOutputChunk {
                    stream: *stream,
                    text: (*text).into(),
                })
                .collect(),
            capture_failed: false,
            truncated: false,
            done,
        }
    }

    fn retained(watch: &JobWatch) -> usize {
        let output = watch.output.as_ref().unwrap();
        let bytes = output.chunks.iter().map(|c| c.text.len()).sum();
        assert_eq!(bytes, watch.retained);
        bytes
    }

    /// The Jobs drawer advertises a 128 KiB tail of decoded UTF-8; it must hold
    /// for appended deltas and replacements alike, at scalar boundaries.
    #[test]
    fn job_watch_merge_keeps_advertised_utf8_tail() {
        use ChatOutputStream::{Stderr, Stdout};
        let mut state = AppState::new("project".into());
        state.install_chat(Box::new(test_chat()));
        state.drawer.job_watch = Some(JobWatch::new("job".into()));
        let send = |state: &mut AppState, id: &str, reset: bool, output: ChatJobOutput| {
            state.apply_chat_event(ChatEvent::JobOutput {
                job_id: id.into(),
                reset,
                output,
            });
        };

        // Many small mixed-stream deltas: sticky flags, latest done, unrelated ids ignored.
        let mut first = job_output(&[(Stdout, "a")], false);
        first.capture_failed = true;
        send(&mut state, "job", false, first);
        let line = "b".repeat(64);
        for i in 0..JOB_OUTPUT_TAIL / 64 + 4 {
            let stream = if i % 2 == 0 { Stdout } else { Stderr };
            send(
                &mut state,
                "job",
                false,
                job_output(&[(stream, &line)], false),
            );
        }
        send(
            &mut state,
            "other",
            true,
            job_output(&[(Stdout, "zz")], true),
        );
        let watch = state.drawer.job_watch.as_ref().unwrap();
        let output = watch.output.as_ref().unwrap();
        assert_eq!(retained(watch), JOB_OUTPUT_TAIL);
        assert_eq!(output.chunks.len(), JOB_OUTPUT_TAIL / 64);
        assert_eq!(
            (output.chunks[0].stream, output.chunks[1].stream),
            (Stdout, Stderr)
        );
        assert!(output.capture_failed && output.truncated && !output.done);

        // Large reset replaces everything and trims the multibyte head at the next scalar.
        let head = "é".repeat(JOB_OUTPUT_TAIL / 2 + 1);
        send(
            &mut state,
            "job",
            true,
            job_output(&[(Stderr, &head), (Stdout, "tail\n")], false),
        );
        let watch = state.drawer.job_watch.as_ref().unwrap();
        let output = watch.output.as_ref().unwrap();
        assert!(retained(watch) <= JOB_OUTPUT_TAIL);
        assert_eq!(retained(watch), JOB_OUTPUT_TAIL - 1);
        assert!(output.chunks[0].text.starts_with('é'));
        assert_eq!(output.chunks[1].text, "tail\n");
        assert!(output.truncated && !output.capture_failed);

        // Final completion within budget keeps local truncation sticky.
        send(&mut state, "job", false, job_output(&[], true));
        let output = state
            .drawer
            .job_watch
            .as_ref()
            .unwrap()
            .output
            .as_ref()
            .unwrap();
        assert!(output.done && output.truncated);

        // An untrimmed reset reports exactly what the host sent.
        send(&mut state, "job", true, job_output(&[(Stdout, "ok")], true));
        let output = state
            .drawer
            .job_watch
            .as_ref()
            .unwrap()
            .output
            .as_ref()
            .unwrap();
        assert!(!output.truncated && output.done);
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
    fn tool_call_delta_keeps_omitted_arguments_and_replaces_sent_ones() {
        let mut chat = test_chat();
        let call = |arguments: Option<serde_json::Value>| ChatDelta::ToolCall {
            index: 0,
            id: "call".into(),
            name: "bash".into(),
            arguments,
            partial: true,
        };
        let args = |chat: &ChatState| match &chat.streaming.as_ref().unwrap()[0] {
            ChatBlock::ToolCall { arguments, .. } => arguments.clone(),
            block => panic!("not a tool call: {block:?}"),
        };
        apply_delta(&mut chat, call(None));
        assert_eq!(args(&chat), serde_json::Value::Null);
        apply_delta(&mut chat, call(Some(serde_json::json!({ "cmd": "ls" }))));
        apply_delta(&mut chat, call(None));
        assert_eq!(args(&chat), serde_json::json!({ "cmd": "ls" }));
        apply_delta(&mut chat, call(Some(serde_json::json!({ "cmd": "pwd" }))));
        assert_eq!(args(&chat), serde_json::json!({ "cmd": "pwd" }));
    }

    #[test]
    fn child_mirror_receives_its_own_tools_and_catalog() {
        let mut state = AppState::new("project".into());
        state.install_chat(Box::new(test_chat()));
        inspect_child_and_watch_job(&mut state);
        let tool: axome_protocol::chat::ChatSessionTool =
            serde_json::from_value(serde_json::json!({
                "name": "child_tool", "summary": "", "description": "", "parameters": null,
                "exposure": "direct", "promoted": false, "allowedInMode": true,
            }))
            .unwrap();
        state.apply_child_event(ChatEvent::SessionTools { tools: vec![tool] });
        state.apply_child_event(ChatEvent::ExtensionCatalog {
            commands: vec![],
            tool_origins: BTreeMap::from([("child_tool".into(), "ext".into())]),
            diagnostics: vec!["child diagnostic".into()],
            toolbox: Default::default(),
        });
        let child = state.drawer.inspected_child_state.as_ref().unwrap();
        assert_eq!(child.session_tools[0].name, "child_tool");
        assert_eq!(child.extension_diagnostics, ["child diagnostic"]);
        assert_eq!(child.tool_origins["child_tool"], "ext");
        let root = state.chat.as_ref().unwrap();
        assert!(root.session_tools.is_empty() && root.extension_diagnostics.is_empty());
    }

    #[test]
    fn live_replacement_reports_review_files_and_title_invalidations() {
        let mut state = AppState::new("project".into());
        let chat = review_branch();
        state.install_chat(Box::new(chat.clone()));
        let mut live = chat.live.clone();
        let apply = |state: &mut AppState, live: &ChatLive| {
            state.apply_chat_event(ChatEvent::Live {
                live: Box::new(live.clone()),
            })
        };

        // Identical live state invalidates nothing.
        assert_eq!(apply(&mut state, &live), ChatInvalidation::default());

        // Same plan target under a new revision and title: files + title only.
        live.files_revision = 1;
        live.title = Some("Titled".into());
        let changed = apply(&mut state, &live);
        assert!(changed.files && changed.title && !changed.review && !changed.branch);

        // Different plan file is a different target.
        live.reviews[0].result = serde_json::json!({ "file": "local://other.md" });
        let changed = apply(&mut state, &live);
        assert!(changed.review && !changed.files && !changed.title);

        // A non-plan review has no target either, so only presence tracks dismissal.
        live.reviews[0].plan = false;
        assert!(apply(&mut state, &live).review);
        live.reviews.clear();
        let changed = apply(&mut state, &live);
        assert!(changed.review_dismissed && !changed.review);

        // A branch snapshot is distinct and still compares against the prior live state.
        let changed = state.apply_chat_event(ChatEvent::Snapshot {
            state: Box::new(chat),
        });
        assert!(changed.branch && changed.files && changed.title && changed.review);
        assert!(!changed.review_dismissed);
    }

    #[test]
    fn change_display_path_strips_folder_root_and_scopes_urls() {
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

    #[test]
    fn fork_gating_and_targets_follow_capabilities_semantic_leaf_and_busy_state() {
        use axome_protocol::chat::{ChatEntry, ChatEntryBody, ChatStopReason, ChatUsage};

        let user = |id: &str| ChatEntry {
            id: id.into(),
            timestamp: String::new(),
            body: ChatEntryBody::User {
                parts: vec![],
                anchor: None,
                siblings: vec![],
                from: None,
                keywords: vec![],
                request_id: None,
            },
        };
        let assistant = |id: &str| ChatEntry {
            id: id.into(),
            timestamp: String::new(),
            body: ChatEntryBody::Assistant {
                blocks: vec![],
                model: "test/m".into(),
                service_tier: ChatServiceTier::Standard,
                thinking: None,
                usage: ChatUsage {
                    input: 0,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    total_tokens: 0,
                    cost: None,
                    cost_billed: false,
                },
                stop_reason: ChatStopReason::Stop,
                error: None,
                failure: None,
                duration_ms: None,
                setup: None,
            },
        };
        let model_change = |id: &str| ChatEntry {
            id: id.into(),
            timestamp: String::new(),
            body: ChatEntryBody::ModelChange {
                model: "test/m2".into(),
            },
        };
        let backend_change = |id: &str| ChatEntry {
            id: id.into(),
            timestamp: String::new(),
            body: ChatEntryBody::BackendChange {
                from: ChatBackend::Native,
                to: ChatBackend::Driver {
                    driver: "agy".into(),
                },
                seeded: true,
            },
        };

        let mut state = AppState::new(String::new());
        assert!(!state.can_fork());
        assert!(state.fork_block_reason(None).is_some());
        assert_eq!(state.latest_fork_target(), None);

        let mut chat = test_chat();
        chat.live.running = false;
        chat.entries = vec![user("u1"), assistant("a1"), model_change("m1")];
        state.install_chat(Box::new(chat));

        // Leaf-only session: trailing metadata doesn't hide assistant leaf, off-branch IDs
        // and User entries are never leaves, and latest_fork_target falls back to leaf.
        {
            let c = state.chat.as_mut().unwrap();
            c.capabilities.can_fork_leaf = true;
            c.capabilities.can_fork_at_entry = false;
            c.capabilities.can_fork_while_running = false;
        }
        assert!(state.can_fork());
        assert_eq!(state.fork_block_reason(None), None);
        assert_eq!(state.fork_block_reason(Some("a1")), None);
        assert_eq!(
            state.fork_block_reason(Some("u1")),
            Some("Forking is not supported by this session.")
        );
        assert_eq!(
            state.fork_block_reason(Some("off-branch")),
            Some("Forking is not supported by this session.")
        );
        assert_eq!(state.latest_fork_target().as_deref(), Some("a1"));

        // Running without can_fork_while_running blocks with busy reason.
        state.chat.as_mut().unwrap().live.running = true;
        assert!(state.can_fork());
        assert_eq!(
            state.fork_block_reason(None),
            Some("Wait for the current run to finish before forking.")
        );
        assert_eq!(
            state.fork_block_reason(Some("a1")),
            Some("Wait for the current run to finish before forking.")
        );

        // Trailing User entry becomes the semantic leaf (not forkable in leaf-only mode).
        state.chat.as_mut().unwrap().live.running = false;
        state.chat.as_mut().unwrap().entries.push(user("u2"));
        assert_eq!(
            state.fork_block_reason(Some("u2")),
            Some("Forking is not supported by this session.")
        );
        assert_eq!(
            state.fork_block_reason(Some("a1")),
            Some("Forking is not supported by this session.")
        );
        assert_eq!(state.latest_fork_target(), None);

        // Trailing BackendChange is a non-User conversational leaf.
        state
            .chat
            .as_mut()
            .unwrap()
            .entries
            .push(backend_change("bc1"));
        assert_eq!(state.fork_block_reason(Some("bc1")), None);
        assert_eq!(state.latest_fork_target().as_deref(), Some("bc1"));

        // Entry-level forking allows User, non-leaf, and off-branch IDs, and targets latest User.
        {
            let c = state.chat.as_mut().unwrap();
            c.capabilities.can_fork_leaf = false;
            c.capabilities.can_fork_at_entry = true;
        }
        assert!(state.can_fork());
        assert_eq!(state.fork_block_reason(Some("u1")), None);
        assert_eq!(state.fork_block_reason(Some("off-branch")), None);
        assert_eq!(state.fork_block_reason(Some("bc1")), None);
        assert_eq!(state.latest_fork_target().as_deref(), Some("u2"));

        // No fork capabilities at all.
        {
            let c = state.chat.as_mut().unwrap();
            c.capabilities.can_fork_leaf = false;
            c.capabilities.can_fork_at_entry = false;
        }
        assert!(!state.can_fork());
        assert_eq!(
            state.fork_block_reason(None),
            Some("Forking is not supported by this session.")
        );
        assert_eq!(state.latest_fork_target(), None);
    }

    #[test]
    fn artifact_approval_draft_syncs_preserves_edits_and_clears_focus() {
        let approval =
            |call_id: &str,
             existing_id: Option<&str>,
             allow_auto: bool,
             default_auto: bool,
             default_expiry: ArtifactExpiry| ChatArtifactApproval {
                existing_id: existing_id.map(str::to_owned),
                default_expiry,
                total_bytes: 2048,
                allow_auto_approve: allow_auto,
                auto_approve_default: default_auto,
                ..test_artifact_approval(call_id)
            };

        let mut state = AppState::new(String::new());
        let mut chat = test_chat();
        let first = approval("a1", None, true, false, ArtifactExpiry::Days30);
        chat.live.artifact_approvals = vec![first];
        state.install_chat(Box::new(chat));

        let draft = state.artifact_draft.as_mut().unwrap();
        assert_eq!(draft.call_id, "a1");
        assert_eq!(draft.expiry, ArtifactExpiry::Days30);
        assert!(!draft.auto_approve);
        assert!(draft.can_customize_slug);
        assert!(draft.allow_auto_approve);
        draft.custom_slug = "  my-report  ".into();
        draft.auto_approve = true;
        draft.cycle_expiry(1);
        assert_eq!(draft.expiry, ArtifactExpiry::Days90);

        let input = draft.to_input();
        assert_eq!(input.custom_slug.as_deref(), Some("my-report"));
        assert_eq!(input.expiry, ArtifactExpiry::Days90);
        assert!(input.auto_approve);
        assert!(input.password.is_none());

        // Same call_id preserves user edits across live updates.
        let mut live = state.chat.as_ref().unwrap().live.clone();
        live.running = !live.running;
        state.apply_chat_event(ChatEvent::Live {
            live: Box::new(live.clone()),
        });
        assert_eq!(
            state.artifact_draft.as_ref().unwrap().custom_slug,
            "  my-report  "
        );
        state.focus = Focus::ArtifactCard;

        // New call_id replaces draft and respects allow_auto_approve=false + existing_id.
        let second = approval("a2", Some("existing"), false, true, ArtifactExpiry::Hours24);
        live.artifact_approvals = vec![second];
        state.apply_chat_event(ChatEvent::Live {
            live: Box::new(live.clone()),
        });
        let draft = state.artifact_draft.as_ref().unwrap();
        assert_eq!(draft.call_id, "a2");
        assert!(draft.custom_slug.is_empty());
        assert_eq!(draft.expiry, ArtifactExpiry::Hours24);
        assert!(!draft.auto_approve);
        assert!(!draft.can_customize_slug);
        assert!(!draft.allow_auto_approve);
        let input = draft.to_input();
        assert_eq!(input.custom_slug, None);
        assert!(!input.auto_approve);

        // Disappearing approval clears draft and restores composer focus.
        live.artifact_approvals.clear();
        state.apply_chat_event(ChatEvent::Live {
            live: Box::new(live),
        });
        assert!(state.artifact_draft.is_none());
        assert_eq!(state.focus, Focus::Composer);
    }
}
