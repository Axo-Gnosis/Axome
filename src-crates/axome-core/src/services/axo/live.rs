use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    future::Future,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, OnceLock, Weak,
    },
};

use axo::store::{Entry, EntryId, SeqEntry};
use axo::{LiveSnapshot, MaintenanceKind, PromptRequest, SessionEvent};
use axo_agent::{AgentEvent, AgentMessage};
use axo_ai::{AssistantBlock, AssistantEvent, Message};
use axome_protocol::chat::*;
use axome_protocol::memory::MemoryCaptureTrigger;
use parking_lot::Mutex;
use tokio::sync::{broadcast, oneshot, watch, Notify};

use super::extensions::SessionExtensions;
use super::{axo_error, convert, history, AxoService};
use crate::{errors::ApiError, events::EventSink};

fn prompt_driver_stopped() -> ApiError {
    ApiError::Internal("axo prompt driver stopped".into())
}

pub(super) const MAX_JOB_SCROLLBACK_BYTES: u64 = 128 * 1024;
const MAX_STRIP_CELLS: usize = 120;
const TOOL_ARG_DELTA_THROTTLE: std::time::Duration = std::time::Duration::from_millis(50);
const NESTED_LIVE_THROTTLE: std::time::Duration = std::time::Duration::from_millis(50);
const JOB_LIVE_THROTTLE: std::time::Duration = std::time::Duration::from_millis(100);

#[derive(Default)]
struct NestedTracker {
    total: u32,
    running: u32,
    failed: u32,
    tool_counts: Vec<(String, u32)>,
    cells: VecDeque<ChatNestedCellState>,
    dropped: usize,
    cell_index: HashMap<String, usize>,
}

impl NestedTracker {
    fn bump_tool(&mut self, name: &str) {
        if let Some((_, count)) = self.tool_counts.iter_mut().find(|(n, _)| n == name) {
            *count += 1;
        } else {
            self.tool_counts.push((name.to_owned(), 1));
        }
    }

    fn push_cell(&mut self, state: ChatNestedCellState) -> usize {
        let pos = self.dropped + self.cells.len();
        self.cells.push_back(state);
        if self.cells.len() > MAX_STRIP_CELLS {
            self.cells.pop_front();
            self.dropped += 1;
        }
        pos
    }

    fn record_completed(&mut self, name: &str, is_error: bool) {
        self.total += 1;
        if is_error {
            self.failed += 1;
        }
        self.bump_tool(name);
        self.push_cell(if is_error {
            ChatNestedCellState::Error
        } else {
            ChatNestedCellState::Done
        });
    }

    fn start(&mut self, call_id: &str, name: &str) {
        self.total += 1;
        self.running += 1;
        self.bump_tool(name);
        let pos = self.push_cell(ChatNestedCellState::Running);
        self.cell_index.insert(call_id.to_owned(), pos);
    }

    fn finish(&mut self, call_id: &str, is_error: bool) {
        self.running = self.running.saturating_sub(1);
        if is_error {
            self.failed += 1;
        }
        if let Some(pos) = self.cell_index.remove(call_id) {
            if pos >= self.dropped {
                if let Some(cell) = self.cells.get_mut(pos - self.dropped) {
                    *cell = if is_error {
                        ChatNestedCellState::Error
                    } else {
                        ChatNestedCellState::Done
                    };
                }
            }
        }
    }

    fn to_progress(&self, root_call_id: &str) -> ChatNestedProgress {
        ChatNestedProgress {
            root_call_id: root_call_id.to_owned(),
            total: self.total,
            running: self.running,
            failed: self.failed,
            tool_counts: self.tool_counts.clone(),
            cells: self.cells.iter().copied().collect(),
        }
    }
}

struct OpenToolCall {
    id: String,
    name: String,
    raw: String,
    last_emit: Option<std::time::Instant>,
    emitted_len: usize,
}

pub(super) fn same_sink(a: &EventSink<ChatEvent>, b: &EventSink<ChatEvent>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

pub(super) fn utf8_tail(bytes: &[u8], truncated: bool) -> String {
    let mut start = 0;
    if truncated {
        while start < bytes.len() && start < 3 && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
            start += 1;
        }
    }
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

// Keep an unfinished UTF-8 suffix until the next flush; never join different streams.
pub(super) fn decode_output(
    chunks: Vec<axo::OutputChunk>,
    pending: &mut Option<axo::OutputChunk>,
    truncated: bool,
    done: bool,
) -> Vec<ChatOutputChunk> {
    let mut merged: Vec<axo::OutputChunk> = Vec::new();
    for chunk in pending.take().into_iter().chain(chunks) {
        if let Some(last) = merged.last_mut().filter(|last| last.stream == chunk.stream) {
            last.bytes.extend(chunk.bytes);
        } else {
            merged.push(chunk);
        }
    }
    if !done {
        if let Some(last) = merged.last_mut() {
            let mut start = 0;
            while start < last.bytes.len() {
                match std::str::from_utf8(&last.bytes[start..]) {
                    Ok(_) => break,
                    Err(error) => {
                        start += error.valid_up_to();
                        if let Some(len) = error.error_len() {
                            start += len;
                        } else {
                            *pending = Some(axo::OutputChunk {
                                stream: last.stream,
                                bytes: last.bytes.split_off(start),
                            });
                            break;
                        }
                    }
                }
            }
        }
    }
    merged
        .into_iter()
        .enumerate()
        .filter_map(|(index, chunk)| {
            let text = utf8_tail(&chunk.bytes, truncated && index == 0);
            (!text.is_empty()).then_some(ChatOutputChunk {
                stream: match chunk.stream {
                    axo::OutputStream::Stdout => ChatOutputStream::Stdout,
                    axo::OutputStream::Stderr => ChatOutputStream::Stderr,
                    axo::OutputStream::Merged => ChatOutputStream::Merged,
                },
                text,
            })
        })
        .collect()
}

pub(super) async fn read_tail(
    output: &axo::CommandOutput,
) -> Result<
    (
        axo::OutputProgress,
        bool,
        Vec<ChatOutputChunk>,
        Option<axo::OutputChunk>,
    ),
    ApiError,
> {
    let progress = *output.progress().borrow();
    let truncated = progress.bytes > MAX_JOB_SCROLLBACK_BYTES;
    let start = progress.bytes.saturating_sub(MAX_JOB_SCROLLBACK_BYTES);
    let raw = output
        .read_chunks(start..progress.bytes)
        .await
        .map_err(|error| ApiError::Io(error.to_string()))?;
    let mut pending = None;
    let chunks = decode_output(raw, &mut pending, truncated, progress.done);
    Ok((progress, truncated, chunks, pending))
}

pub(crate) struct LiveSession {
    pub id: String,
    pub folder: PathBuf,
    pub root_id: Option<String>,
    /// A reopened root is registered before the requested child. Both stay read-only
    /// until the root's Done mark has been cleared under the registry lock.
    pub(super) pending_resume: AtomicBool,
    pub session: Arc<axo::Session>,
    pub engine: Arc<super::engine::Engine>,
    pub(super) extension_owner: SessionExtensions,
    pub(super) models: Arc<axo_ai::Models>,
    service: Weak<AxoService>,
    state: Mutex<RelayState>,
    relay: OnceLock<tokio::task::AbortHandle>,
    tasks: tokio_util::task::TaskTracker,
    maintenance_starts: watch::Sender<u64>,
    pins: AtomicUsize,
    /// Input being handed to axo (prompt, steer, follow-up, resume, plan work). Raised under the
    /// registry lock and dropped once axo holds the input, so `finish` never evicts it unseen.
    admitting: AtomicUsize,
    /// Woken whenever the relay may have gone idle, and on retirement.
    idle: Notify,
    /// Set when the relay stops; no idle notification follows.
    retired: AtomicBool,
    /// Set once a user or assistant message lands while this session is open;
    /// closing a chat that was only viewed must not run a memory capture.
    conversed: AtomicBool,
    /// Set once the automatic title has had its chance: the chat loaded with a reply, or its
    /// first good reply arrived.
    titling: AtomicBool,
    /// A title request is in flight; only one runs at a time.
    title_running: AtomicBool,
}

struct RelayState {
    entries: Vec<SeqEntry>,
    path: Vec<usize>,
    streaming: Option<Vec<ChatBlock>>,
    tool_arg_buffers: HashMap<usize, OpenToolCall>,
    nested_runs: BTreeMap<String, NestedTracker>,
    last_nested_broadcast: Option<tokio::time::Instant>,
    nested_dirty: BTreeSet<String>,
    last_job_broadcast: Option<tokio::time::Instant>,
    job_dirty: bool,
    live: ChatLive,
    commands: Vec<ChatCommand>,
    tool_origins: BTreeMap<String, String>,
    extension_diagnostics: Vec<String>,
    toolbox: ChatToolbox,
    session_tools: Vec<ChatSessionTool>,
    is_child: bool,
    root_session_id: Option<String>,
    child_meta: Option<ChatChildMeta>,
    backend: ChatBackend,
    capabilities: ChatCapabilities,
    subscribers: Vec<(String, EventSink<ChatEvent>)>,
    waiters: HashMap<String, oneshot::Sender<()>>,
    submitted: bool,
    context: Option<axo::ContextUsage>,
    /// A persona change was published; its tools land with the next `Context` event.
    catalog_stale: bool,
    tree_usage: axo_ai::Usage,
    has_children: bool,
    job_watchers: HashMap<String, tokio::task::AbortHandle>,
    last_projection: Option<LiveProjection>,
    updated_at: i64,
}

#[derive(PartialEq, Eq)]
struct LiveProjection {
    summary: ChatLiveSummary,
    title: String,
    icon: Option<String>,
}

/// Nobody has named the session: no name, and no record of who set one.
fn untitled(session: &axo::Session) -> bool {
    session.name().is_none() && session.name_source().is_none()
}

fn maintenance(kind: MaintenanceKind) -> ChatMaintenance {
    match kind {
        MaintenanceKind::Compact => ChatMaintenance::Compact,
        MaintenanceKind::Shake => ChatMaintenance::Shake,
        MaintenanceKind::BackendSwitch => ChatMaintenance::BackendSwitch,
    }
}

fn chat_review(
    modes: &[Arc<axo::ModeSpec>],
    call_id: String,
    mode: String,
    result: serde_json::Value,
) -> ChatReview {
    let plan = modes
        .iter()
        .find(|spec| spec.name == mode)
        .is_some_and(|spec| convert::mode_is_plan(spec));
    ChatReview {
        call_id,
        mode,
        result,
        plan,
    }
}

impl RelayState {
    fn new(
        entries: Vec<SeqEntry>,
        snapshot: LiveSnapshot,
        extension_diagnostics: Vec<String>,
        toolbox: ChatToolbox,
        root_session_id: Option<String>,
        child_meta: Option<ChatChildMeta>,
        session: &axo::Session,
        artifact_approvals: Vec<axome_protocol::share::ChatArtifactApproval>,
    ) -> Self {
        let is_child = root_session_id.is_some();
        let tools = session.tools();
        let tool_origins = convert::tool_origins(&tools);
        let session_tools = convert::session_tools(tools);
        let commands = convert::commands(session);
        let path = convert::branch(&entries);
        let model = &snapshot.setup.effective.model;
        let context = snapshot.context;
        let has_children = entries
            .iter()
            .any(|s| matches!(*s.entry, Entry::ChildStart { .. }))
            || snapshot
                .jobs
                .iter()
                .any(|j| matches!(j.kind, axo::JobKind::Child { .. }));
        let stats = convert::stats(
            &entries,
            &path,
            Self::selection_window(session, model.as_ref()),
            context,
            has_children.then_some(&snapshot.tree_usage),
        );
        let queue = convert::queued(&snapshot.queued);
        let jobs: Vec<ChatJob> = snapshot
            .jobs
            .iter()
            .map(|job| convert::job(job, false))
            .collect();
        let active_roots: HashSet<&str> = snapshot
            .pending_tool_calls
            .iter()
            .map(|c| c.id.as_str())
            .chain(jobs.iter().filter_map(|j| {
                matches!(j.kind, ChatJobKind::Script { .. })
                    .then_some(j.call_id.as_deref())
                    .flatten()
            }))
            .collect();
        let mut nested_runs: BTreeMap<String, NestedTracker> = BTreeMap::new();
        for &idx in &path {
            if let Entry::NestedToolCall {
                root_call_id,
                name,
                is_error,
                ..
            } = &*entries[idx].entry
            {
                if active_roots.contains(root_call_id.as_str()) {
                    nested_runs
                        .entry(root_call_id.clone())
                        .or_default()
                        .record_completed(name, *is_error);
                }
            }
        }
        for pending in &snapshot.pending_nested_calls {
            nested_runs
                .entry(pending.parent_call_id.clone())
                .or_default()
                .start(&pending.call.id, &pending.call.name);
        }
        let nested_calls = nested_runs
            .iter()
            .map(|(root, tracker)| tracker.to_progress(root))
            .collect();
        let modes = session.modes();
        let live = ChatLive {
            title: convert::title(&entries),
            running: snapshot.running,
            maintenance: snapshot.maintenance.map(maintenance),
            icon: session.icon(),
            selected: convert::setup(&snapshot.setup.selected),
            effective: convert::setup(&snapshot.setup.effective),
            tools: snapshot
                .pending_tool_calls
                .iter()
                .map(|call| ChatToolRun {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: serde_json::Value::Object(call.arguments.clone()),
                    output: Vec::new(),
                    details: None,
                })
                .collect(),
            nested_calls,
            queue,
            questions: snapshot
                .pending_questions
                .into_iter()
                .map(|(call_id, blocks)| ChatQuestions {
                    call_id,
                    blocks: blocks.iter().map(convert::ask_block).collect(),
                    deadline_ms: None,
                })
                .collect(),
            retry: None,
            stats,
            auto_paused: snapshot.auto_paused,
            jobs,
            reviews: snapshot
                .pending_result
                .into_iter()
                .map(|result| chat_review(&modes, result.call_id, result.mode, result.result))
                .collect(),
            artifact_approvals,
            files_revision: 0,
            available_models: convert::live_models(session),
            available_thinking: session
                .available_thinking()
                .into_iter()
                .map(convert::thinking_to_wire)
                .collect(),
        };
        let submitted = entries
            .iter()
            .any(|seq| matches!(*seq.entry, Entry::Submission { .. }));
        let mut tool_arg_buffers = HashMap::new();
        let streaming = snapshot.streaming.as_ref().map(|m| {
            let mut blocks: Vec<ChatBlock> = m.content.iter().map(convert::block).collect();
            for (&index, raw) in &snapshot.streaming_tool_args {
                if let Some(ChatBlock::ToolCall {
                    id, name, partial, ..
                }) = blocks.get_mut(index)
                {
                    *partial = true;
                    tool_arg_buffers.insert(
                        index,
                        OpenToolCall {
                            id: id.clone(),
                            name: name.clone(),
                            raw: raw.clone(),
                            last_emit: None,
                            emitted_len: raw.len(),
                        },
                    );
                }
            }
            blocks
        });
        Self {
            entries,
            path,
            streaming,
            tool_arg_buffers,
            nested_runs,
            last_nested_broadcast: None,
            nested_dirty: BTreeSet::new(),
            last_job_broadcast: None,
            job_dirty: false,
            live,
            commands,
            tool_origins,
            extension_diagnostics,
            toolbox,
            session_tools,
            is_child,
            root_session_id,
            child_meta,
            backend: convert::backend(&snapshot.backend),
            capabilities: convert::capabilities(snapshot.capabilities),
            subscribers: Vec::new(),
            waiters: HashMap::new(),
            submitted,
            catalog_stale: false,
            context,
            tree_usage: snapshot.tree_usage,
            has_children,
            job_watchers: HashMap::new(),
            last_projection: None,
            updated_at: chrono::Utc::now().timestamp_millis(),
        }
    }

    fn sync_setup(
        &mut self,
        session: &axo::Session,
        setup: &axo::SetupSnapshot,
        refresh_context: bool,
        force_catalog: bool,
    ) -> bool {
        let mut changed = false;
        let selected = convert::setup(&setup.selected);
        let effective = convert::setup(&setup.effective);
        let model_changed = self.live.effective.model != effective.model;
        let persona_changed = self.live.effective.agent != effective.agent;
        let scope_changed = persona_changed || self.live.effective.mode != effective.mode;
        changed |= self.live.selected != selected || self.live.effective != effective;
        self.live.selected = selected;
        self.live.effective = effective;
        let window = Self::selection_window(session, setup.effective.model.as_ref());
        if refresh_context {
            self.context = session.context_usage();
            self.refresh_stats(window);
            changed = true;
        } else if model_changed {
            self.context = None;
            self.refresh_stats(window);
            changed = true;
        } else if matches!(self.backend, ChatBackend::Native)
            && self.live.stats.context_window != window
        {
            self.context = None;
            self.refresh_stats(window);
            changed = true;
        } else if self.context.is_none() && self.live.stats.context_window != window {
            self.refresh_stats(window);
            changed = true;
        }
        let available_models = convert::live_models(session);
        let available_thinking: Vec<_> = session
            .available_thinking()
            .into_iter()
            .map(convert::thinking_to_wire)
            .collect();
        if self.live.available_models != available_models
            || self.live.available_thinking != available_thinking
        {
            self.live.available_models = available_models;
            self.live.available_thinking = available_thinking;
            changed = true;
        }
        // Tool allowance follows the effective persona and mode.
        if force_catalog || scope_changed {
            self.refresh_catalog(session, None);
        }
        // axo publishes Setup before it installs a new persona's tools; its Context event follows them.
        self.catalog_stale |= persona_changed;
        changed
    }

    fn refresh_stats(&mut self, fallback_window: u64) {
        self.live.stats = convert::stats(
            &self.entries,
            &self.path,
            fallback_window,
            self.context,
            self.has_children.then_some(&self.tree_usage),
        );
    }

    fn selection_window(session: &axo::Session, model: Option<&axo::ActiveModel>) -> u64 {
        let Some(model) = model else {
            return 0;
        };
        let Some(window) = model.context_window() else {
            return 0;
        };
        match model {
            // Native models follow axo's configured compaction.max_context cap; external drivers
            // own their own context window and report their true ceiling via SessionEvent::Context.
            axo::ActiveModel::Registry(_) => session
                .config()
                .settings
                .compaction
                .max_context
                .map_or(window, |cap| cap.min(window)),
            axo::ActiveModel::Driver(_) => window,
        }
    }

    fn refresh_catalog(
        &mut self,
        session: &axo::Session,
        extension: Option<(Vec<String>, ChatToolbox)>,
    ) {
        let tools = session.tools();
        let tool_origins = convert::tool_origins(&tools);
        let tools = convert::session_tools(tools);
        if tools != self.session_tools {
            self.session_tools = tools.clone();
            self.broadcast(ChatEvent::SessionTools { tools });
        }
        let commands = convert::commands(session);
        let (diagnostics, toolbox) = match extension {
            Some((diagnostics, toolbox)) => (Some(diagnostics), Some(toolbox)),
            None => (None, None),
        };
        if commands != self.commands
            || tool_origins != self.tool_origins
            || diagnostics
                .as_ref()
                .is_some_and(|value| value != &self.extension_diagnostics)
            || toolbox.as_ref().is_some_and(|value| value != &self.toolbox)
        {
            self.commands = commands;
            self.tool_origins = tool_origins;
            if let Some(diagnostics) = diagnostics {
                self.extension_diagnostics = diagnostics;
            }
            if let Some(toolbox) = toolbox {
                self.toolbox = toolbox;
            }
            self.broadcast(ChatEvent::ExtensionCatalog {
                commands: self.commands.clone(),
                tool_origins: self.tool_origins.clone(),
                diagnostics: self.extension_diagnostics.clone(),
                toolbox: self.toolbox.clone(),
            });
        }
    }

    fn snapshot(&self, id: &str) -> ChatState {
        ChatState {
            session_id: id.to_owned(),
            entries: convert::path_entries(&self.entries, &self.path),
            streaming: self.streaming.clone(),
            live: self.live.clone(),
            commands: self.commands.clone(),
            tool_origins: self.tool_origins.clone(),
            extension_diagnostics: self.extension_diagnostics.clone(),
            session_tools: self.session_tools.clone(),
            toolbox: self.toolbox.clone(),
            read_only: false,
            blocked: None,
            is_child: self.is_child,
            root_session_id: self.root_session_id.clone(),
            child_meta: self.child_meta.clone(),
            backend: self.backend.clone(),
            capabilities: self.capabilities,
        }
    }

    fn busy(&self) -> bool {
        self.live.running
            || self.live.maintenance.is_some()
            || !self.live.questions.is_empty()
            || !self.live.reviews.is_empty()
            || !self.live.artifact_approvals.is_empty()
            || self.live.jobs.iter().any(|job| job.status.is_active())
    }

    fn waiting_agent_text(&self) -> Option<String> {
        // A review can outlive its run, even while a revision is in progress. Only
        // preview that run if we find the reviewed call on this branch. Asks lead.
        let mut review = if self.live.questions.is_empty() {
            match self.live.reviews.first() {
                Some(review) => Some(review),
                None => {
                    let approval = self.live.artifact_approvals.first()?;
                    let title = approval.title.trim();
                    return Some(if title.is_empty() {
                        "Approve publish".into()
                    } else {
                        format!("Approve publish: {title}")
                    });
                }
            }
        } else {
            None
        };
        let mut skip_end = review.is_some();
        for &at in self.path.iter().rev() {
            match &*self.entries[at].entry {
                Entry::RunEnd { .. } if skip_end => skip_end = false,
                Entry::RunStart { .. } | Entry::RunResumed { .. } | Entry::RunEnd { .. } => break,
                Entry::Message {
                    message: AgentMessage::Llm(message),
                    ..
                } => match message {
                    Message::User(_) => break,
                    Message::ToolResult(result)
                        if review.is_some_and(|r| r.call_id == result.tool_call_id) =>
                    {
                        review = None;
                    }
                    Message::Assistant(assistant) if review.is_none() => {
                        if let Some(text) = history::assistant_preview(assistant) {
                            return Some(text);
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        None
    }

    fn summary(&self) -> ChatLiveSummary {
        let running = self.live.running || self.live.maintenance.is_some();
        let pending_questions = (!self.live.questions.is_empty()).then(|| {
            self.live
                .questions
                .iter()
                .flat_map(|ask| &ask.blocks)
                .filter(|block| !matches!(block, ChatAskBlock::Markdown { .. }))
                .count() as u32
        });
        let pending_reviews = self.live.reviews.len() as u32;
        let pending_artifact_approvals = self.live.artifact_approvals.len() as u32;
        let mut active_commands = 0;
        let mut active_children = 0;
        for job in self.live.jobs.iter().filter(|job| job.status.is_active()) {
            match job.kind {
                ChatJobKind::Command { .. } | ChatJobKind::Script { .. } => active_commands += 1,
                ChatJobKind::Child { .. } => active_children += 1,
            }
        }
        ChatLiveSummary {
            running,
            pending_questions,
            pending_reviews,
            pending_artifact_approvals,
            waiting_agent_text: self.waiting_agent_text(),
            active_commands,
            active_children,
        }
    }

    fn active_title(&self, session: &axo::Session) -> Option<&str> {
        (!self.is_child && (self.busy() || session.path().exists()))
            .then_some(self.live.title.as_deref().unwrap_or_default())
    }

    fn take_projection_change(&mut self, session: &axo::Session) -> bool {
        let projection = self.active_title(session).map(|title| LiveProjection {
            summary: self.summary(),
            title: title.to_owned(),
            icon: self.live.icon.clone(),
        });
        let changed = self.last_projection != projection;
        self.last_projection = projection;
        changed
    }

    fn broadcast(&mut self, event: ChatEvent) {
        self.updated_at = chrono::Utc::now().timestamp_millis();
        // Most sessions have one viewer. Move even a full branch snapshot straight into its queue.
        if let [(_, sink)] = self.subscribers.as_slice() {
            if sink(event).is_err() {
                self.subscribers.clear();
            }
        } else {
            self.subscribers
                .retain(|(_, sink)| sink(event.clone()).is_ok());
        }
    }

    fn broadcast_snapshot(&mut self, id: &str) {
        self.nested_dirty.clear();
        self.job_dirty = false;
        let now = tokio::time::Instant::now();
        self.last_nested_broadcast = Some(now);
        self.last_job_broadcast = Some(now);
        if self.subscribers.is_empty() {
            self.updated_at = chrono::Utc::now().timestamp_millis();
            return;
        }
        let state = Box::new(self.snapshot(id));
        self.broadcast(ChatEvent::Snapshot { state });
    }

    fn sync_nested_calls(&mut self) {
        self.live.nested_calls = self
            .nested_runs
            .iter()
            .map(|(root, tracker)| tracker.to_progress(root))
            .collect();
    }

    fn prune_nested_runs(&mut self) -> bool {
        let before = self.nested_runs.len();
        self.nested_runs.retain(|root, _| {
            self.live.tools.iter().any(|run| run.call_id == *root)
                || self.live.jobs.iter().any(|job| {
                    matches!(job.kind, ChatJobKind::Script { .. })
                        && job.call_id.as_deref() == Some(root.as_str())
                })
        });
        if self.nested_runs.len() != before {
            self.sync_nested_calls();
            true
        } else {
            false
        }
    }

    fn flush_nested(&mut self) {
        let dirty = std::mem::take(&mut self.nested_dirty);
        let mut emitted = false;
        for root in dirty {
            if let Some(tracker) = self.nested_runs.get(&root) {
                self.broadcast(ChatEvent::Delta {
                    delta: ChatDelta::NestedProgress {
                        progress: tracker.to_progress(&root),
                    },
                });
                emitted = true;
            }
        }
        if emitted {
            self.last_nested_broadcast = Some(tokio::time::Instant::now());
        }
    }

    fn broadcast_live(&mut self) {
        self.nested_dirty.clear();
        self.job_dirty = false;
        let now = tokio::time::Instant::now();
        self.last_nested_broadcast = Some(now);
        self.last_job_broadcast = Some(now);
        self.broadcast(ChatEvent::Live {
            live: Box::new(self.live.clone()),
        });
    }

    fn set_block(&mut self, index: usize, block: ChatBlock) {
        let blocks = self.streaming.get_or_insert_with(Vec::new);
        if index == blocks.len() {
            blocks.push(block);
        } else if let Some(slot) = blocks.get_mut(index) {
            *slot = block;
        }
    }

    fn streaming_event(&mut self, event: &AssistantEvent) {
        match event {
            AssistantEvent::Start { .. } => {
                self.streaming = Some(Vec::new());
                self.tool_arg_buffers.clear();
                let retry = self.live.retry.take().is_some();
                self.broadcast(ChatEvent::Delta {
                    delta: ChatDelta::Start,
                });
                if retry {
                    self.broadcast_live();
                }
            }
            AssistantEvent::TextStart { content_index } => self.set_block(
                *content_index,
                ChatBlock::Text {
                    text: String::new(),
                },
            ),
            AssistantEvent::ThinkingStart { content_index } => self.set_block(
                *content_index,
                ChatBlock::Thinking {
                    text: String::new(),
                    redacted: false,
                },
            ),
            AssistantEvent::TextDelta {
                content_index,
                delta,
            } => {
                let blocks = self.streaming.get_or_insert_with(Vec::new);
                if *content_index == blocks.len() {
                    blocks.push(ChatBlock::Text {
                        text: String::new(),
                    });
                }
                if let Some(ChatBlock::Text { text }) = blocks.get_mut(*content_index) {
                    text.push_str(delta);
                }
                self.broadcast(ChatEvent::Delta {
                    delta: ChatDelta::Text {
                        index: *content_index,
                        text: delta.clone(),
                    },
                });
            }
            AssistantEvent::ThinkingDelta {
                content_index,
                delta,
            } => {
                let blocks = self.streaming.get_or_insert_with(Vec::new);
                if *content_index == blocks.len() {
                    blocks.push(ChatBlock::Thinking {
                        text: String::new(),
                        redacted: false,
                    });
                }
                if let Some(ChatBlock::Thinking { text, .. }) = blocks.get_mut(*content_index) {
                    text.push_str(delta);
                }
                self.broadcast(ChatEvent::Delta {
                    delta: ChatDelta::Thinking {
                        index: *content_index,
                        text: delta.clone(),
                    },
                });
            }
            AssistantEvent::ToolCallStart {
                content_index,
                id,
                name,
            } => {
                self.tool_arg_buffers.insert(
                    *content_index,
                    OpenToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        raw: String::new(),
                        last_emit: None,
                        emitted_len: 0,
                    },
                );
                self.set_block(
                    *content_index,
                    ChatBlock::ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: serde_json::Value::Null,
                        partial: true,
                    },
                );
                self.broadcast(ChatEvent::Delta {
                    delta: ChatDelta::ToolCall {
                        index: *content_index,
                        id: id.clone(),
                        name: name.clone(),
                        arguments: None,
                        partial: true,
                    },
                });
            }
            AssistantEvent::ToolCallDelta {
                content_index,
                delta,
            } => {
                // ponytail: growth-proportional emits keep reparsing linear; send raw deltas and parse in the webview if large-argument latency ever matters
                let emit = if let Some(open) = self.tool_arg_buffers.get_mut(content_index) {
                    open.raw.push_str(delta);
                    let time_ok = open
                        .last_emit
                        .is_none_or(|t| t.elapsed() >= TOOL_ARG_DELTA_THROTTLE);
                    let growth_ok = open.raw.len() < 4096
                        || open.raw.len() - open.emitted_len >= open.emitted_len / 16;
                    if time_ok && growth_ok {
                        open.last_emit = Some(std::time::Instant::now());
                        open.emitted_len = open.raw.len();
                        let parsed = serde_json::Value::Object(axo_ai::parse_streaming(&open.raw));
                        Some((open.id.clone(), open.name.clone(), parsed))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((id, name, arguments)) = emit {
                    self.set_block(
                        *content_index,
                        ChatBlock::ToolCall {
                            id: id.clone(),
                            name: name.clone(),
                            arguments: arguments.clone(),
                            partial: true,
                        },
                    );
                    self.broadcast(ChatEvent::Delta {
                        delta: ChatDelta::ToolCall {
                            index: *content_index,
                            id,
                            name,
                            arguments: Some(arguments),
                            partial: true,
                        },
                    });
                }
            }
            AssistantEvent::ToolCallEnd {
                content_index,
                block: block @ AssistantBlock::ToolCall(call),
            } => {
                self.tool_arg_buffers.remove(content_index);
                self.set_block(*content_index, convert::block(block));
                self.broadcast(ChatEvent::Delta {
                    delta: ChatDelta::ToolCall {
                        index: *content_index,
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments: Some(serde_json::Value::Object(call.arguments.clone())),
                        partial: false,
                    },
                });
            }
            AssistantEvent::TextEnd { .. }
            | AssistantEvent::ThinkingEnd { .. }
            | AssistantEvent::ToolCallEnd {
                block: AssistantBlock::Text { .. } | AssistantBlock::Thinking { .. },
                ..
            }
            | AssistantEvent::Done { .. }
            | AssistantEvent::Error { .. } => {}
        }
    }

    // Registry work in the result must happen after releasing this lock.
    fn apply(
        &mut self,
        event: &SessionEvent,
        id: &str,
        session: &axo::Session,
        queue: Option<Vec<ChatQueued>>,
    ) -> Applied {
        let mut followup = Followup::default();
        let mut changed = false;
        let mut nested_changed = false;
        let mut job_changed = false;
        if let Some(queue) = queue {
            changed = self.live.queue != queue;
            self.live.queue = queue;
        }
        match event {
            SessionEvent::Entry(seq) => {
                let previous = self.live.clone();
                let linear = seq.entry.parent_id()
                    == self.path.last().and_then(|at| self.entries[*at].entry.id())
                    && !matches!(
                        *seq.entry,
                        Entry::Leaf { .. } | Entry::ContextEdit { .. } | Entry::Compaction { .. }
                    );
                let at = self.entries.len();
                self.entries.push(seq.clone());
                if linear {
                    self.path.push(at);
                } else {
                    self.path = convert::branch(&self.entries);
                }
                let entry = &*self.entries[at].entry;
                match entry {
                    Entry::Submission { request_id, .. } => {
                        if let Some(request_id) = request_id {
                            if let Some(waiter) = self.waiters.remove(request_id) {
                                let _ = waiter.send(());
                            }
                        }
                        if !self.submitted {
                            self.submitted = true;
                            self.live.title = convert::title(&self.entries);
                            followup.refresh = true;
                        }
                    }
                    Entry::Message { message, .. } => match message {
                        AgentMessage::Llm(Message::Assistant(_)) => {
                            self.streaming = None;
                            self.tool_arg_buffers.clear();
                            self.refresh_stats(self.live.stats.context_window);
                        }
                        AgentMessage::Llm(Message::ToolResult(result)) => {
                            self.live
                                .tools
                                .retain(|run| run.call_id != result.tool_call_id);
                            self.prune_nested_runs();
                        }
                        AgentMessage::Custom(custom) if custom.custom_type == "tool_catalog" => {
                            self.refresh_catalog(session, None);
                        }
                        AgentMessage::Llm(Message::User(_) | Message::System(_))
                        | AgentMessage::Custom(_) => {}
                    },
                    Entry::RunStart { .. } | Entry::RunResumed { .. } => {
                        followup.refresh = !self.is_child;
                    }
                    Entry::RunEnd { .. } => {
                        followup.unseen_run_id = completed_run_id(entry).map(str::to_owned);
                        self.live.tools.clear();
                        self.prune_nested_runs();
                        self.streaming = None;
                        self.tool_arg_buffers.clear();
                        followup.refresh = true;
                        if self.job_dirty {
                            changed = true;
                        }
                    }
                    Entry::SessionInfo { icon, .. } => {
                        self.live.title = convert::title(&self.entries);
                        self.live.icon = icon.clone();
                        followup.refresh = true;
                    }
                    Entry::ChildStart { .. } => {
                        self.has_children = true;
                        self.refresh_stats(self.live.stats.context_window);
                    }
                    Entry::CustomMessage { custom_type, .. } if custom_type == "tool_catalog" => {
                        self.refresh_catalog(session, None);
                    }
                    Entry::ModelChange { .. }
                    | Entry::SubmissionWithdrawn { .. }
                    | Entry::ModeChange { .. }
                    | Entry::AgentChange { .. }
                    | Entry::ThinkingLevelChange { .. }
                    | Entry::ServiceTierChange { .. }
                    | Entry::Usage { .. }
                    | Entry::Side { .. }
                    | Entry::Compaction { .. }
                    | Entry::Custom { .. }
                    | Entry::CustomMessage { .. }
                    | Entry::ContextEdit { .. }
                    | Entry::Label { .. }
                    | Entry::Steps { .. }
                    | Entry::Leaf { .. }
                    | Entry::JobStart { .. }
                    | Entry::NestedToolCall { .. }
                    | Entry::ScriptStore { .. }
                    | Entry::JobEnd { .. }
                    | Entry::FileRestore { .. }
                    | Entry::HostToolCall { .. }
                    | Entry::JobReceipt { .. }
                    | Entry::DriverState { .. }
                    | Entry::BackendChange { .. }
                    | Entry::Unknown(_) => {}
                }
                if !linear {
                    self.broadcast_snapshot(id);
                } else if let Some(entry) = convert::entry(&self.entries, at) {
                    self.broadcast(ChatEvent::Entry { entry });
                }
                changed |= self.live != previous;
            }
            // `running` includes maintenance and navigation ownership; idle is published
            // only after axo drains queued input and wakes, so it is the admission barrier.
            SessionEvent::Activity(activity) => {
                let next = activity.maintenance.map(maintenance);
                let idle = !activity.running && next.is_none();
                changed = self.live.running != activity.running
                    || self.live.maintenance != next
                    || (idle && self.live.retry.is_some());
                self.live.running = activity.running;
                self.live.maintenance = next;
                if idle {
                    self.live.retry = None;
                    followup.unload = true;
                }
            }
            SessionEvent::Agent(AgentEvent::ToolExecutionStart {
                call_id,
                name,
                args,
                parent_call_id: None,
            }) => {
                if !self.live.tools.iter().any(|run| run.call_id == *call_id) {
                    self.live.tools.push(ChatToolRun {
                        call_id: call_id.clone(),
                        name: name.clone(),
                        arguments: serde_json::Value::Object(args.clone()),
                        output: Vec::new(),
                        details: None,
                    });
                    changed = true;
                }
            }
            SessionEvent::Agent(AgentEvent::ToolExecutionStart {
                call_id,
                name,
                parent_call_id: Some(root),
                ..
            }) => {
                self.nested_runs
                    .entry(root.clone())
                    .or_default()
                    .start(call_id, name);
                self.sync_nested_calls();
                self.nested_dirty.insert(root.clone());
                nested_changed = true;
            }
            SessionEvent::Agent(AgentEvent::ToolExecutionUpdate {
                call_id,
                update,
                parent_call_id: None,
            }) => {
                let content = convert::content(&update.content);
                if let Some(run) = self
                    .live
                    .tools
                    .iter_mut()
                    .find(|run| run.call_id == *call_id)
                {
                    run.output = content.clone();
                    run.details = update.details.clone();
                }
                self.broadcast(ChatEvent::Delta {
                    delta: ChatDelta::ToolOutput {
                        call_id: call_id.clone(),
                        content,
                        details: update.details.clone(),
                    },
                });
            }
            SessionEvent::Agent(AgentEvent::ToolExecutionUpdate {
                parent_call_id: Some(_),
                ..
            }) => {}
            SessionEvent::Agent(AgentEvent::ToolExecutionEnd {
                call_id,
                result,
                parent_call_id: Some(root),
                ..
            }) => {
                if let Some(tracker) = self.nested_runs.get_mut(root) {
                    tracker.finish(call_id, result.is_error);
                    self.sync_nested_calls();
                    self.nested_dirty.insert(root.clone());
                    nested_changed = true;
                }
            }
            SessionEvent::Agent(AgentEvent::ToolExecutionEnd {
                call_id,
                parent_call_id: None,
                ..
            }) => {
                let before = self.live.tools.len();
                self.live.tools.retain(|run| run.call_id != *call_id);
                changed = before != self.live.tools.len();
                changed |= self.prune_nested_runs();
            }
            SessionEvent::Agent(AgentEvent::MessageUpdate { event }) => self.streaming_event(event),
            SessionEvent::QuestionPending { call_id, blocks } => {
                let arrival = chrono::Utc::now().timestamp_millis();
                let deadline_ms = session
                    .config()
                    .settings
                    .ask
                    .timeout_ms
                    .and_then(|timeout| i64::try_from(timeout).ok())
                    .and_then(|timeout| arrival.checked_add(timeout));
                let pending = ChatQuestions {
                    call_id: call_id.clone(),
                    blocks: blocks.iter().map(convert::ask_block).collect(),
                    deadline_ms,
                };
                if let Some(row) = self
                    .live
                    .questions
                    .iter_mut()
                    .find(|q| q.call_id == *call_id)
                {
                    *row = pending;
                } else {
                    self.live.questions.push(pending);
                }
                changed = true;
            }
            SessionEvent::QuestionResolved { call_id } => {
                let before = self.live.questions.len();
                self.live.questions.retain(|q| q.call_id != *call_id);
                changed = before != self.live.questions.len();
                followup.unload = true;
            }
            SessionEvent::MaintenanceEnd { error, aborted, .. } => {
                if let Some(message) = error.as_ref().filter(|_| !*aborted) {
                    self.broadcast(ChatEvent::Error {
                        message: message.clone(),
                    });
                }
            }
            SessionEvent::Retry {
                attempt,
                delay_ms,
                max_retries,
                error,
                ..
            } => {
                self.live.retry = Some(ChatRetry {
                    attempt: *attempt,
                    max_retries: *max_retries,
                    delay_ms: *delay_ms,
                    error: error.clone(),
                });
                changed = true;
            }
            SessionEvent::Job(info) => {
                let job = convert::job(info, false);
                let active = job.status.is_active();
                let next_status = job.status;
                let immediate = match self.live.jobs.iter().position(|j| j.id == info.id) {
                    Some(pos) => {
                        let prev_status = self.live.jobs[pos].status;
                        self.live.jobs[pos] = job;
                        !active || prev_status != next_status
                    }
                    None => {
                        self.live.jobs.push(job);
                        true
                    }
                };
                if !active {
                    followup.unload = true;
                }
                let nested_pruned = self.prune_nested_runs();
                if immediate || nested_pruned {
                    changed = true;
                } else {
                    self.job_dirty = true;
                    job_changed = true;
                }
            }
            SessionEvent::JobGone { id } => {
                self.live.jobs.retain(|j| j.id != *id);
                self.prune_nested_runs();
                changed = true;
                followup.unload = true;
            }
            SessionEvent::ModeResult {
                call_id,
                mode,
                result,
                awaiting_review: true,
            } => {
                let review = chat_review(
                    &session.modes(),
                    call_id.clone(),
                    mode.clone(),
                    result.clone(),
                );
                // A session has at most one pending review.
                self.live.reviews = vec![review];
                changed = true;
            }
            SessionEvent::ModeResultResolved { call_id, .. } => {
                let before = self.live.reviews.len();
                self.live.reviews.retain(|r| r.call_id != *call_id);
                changed = before != self.live.reviews.len();
                followup.unload = true;
            }
            SessionEvent::Context(ctx) => {
                if std::mem::take(&mut self.catalog_stale) {
                    self.refresh_catalog(session, None);
                }
                let is_driver = !matches!(self.backend, ChatBackend::Native);
                // Native context events may still describe a model a newer selection just replaced;
                // external drivers are authoritative for their own runtime context window.
                let accept = is_driver
                    || self.live.stats.context_window == 0
                    || ctx.window == self.live.stats.context_window;
                if accept {
                    let mut normalized = *ctx;
                    if normalized.window == 0 {
                        normalized.window = self.live.stats.context_window;
                    }
                    if self.context != Some(normalized) {
                        self.context = Some(normalized);
                        self.refresh_stats(normalized.window);
                        changed = true;
                    }
                }
            }
            SessionEvent::TreeUsage { usage } => {
                self.tree_usage = usage.clone();
                self.refresh_stats(self.live.stats.context_window);
                changed = true;
            }
            SessionEvent::AutoPaused { paused } => {
                self.live.auto_paused = *paused;
                changed = true;
            }
            SessionEvent::Setup(setup) => {
                changed |= self.sync_setup(session, setup, false, false);
            }
            SessionEvent::ToolsChanged => self.refresh_catalog(session, None),
            SessionEvent::SelectionKept { cause, skipped } => {
                for event in convert::selection_kept(cause, skipped) {
                    self.broadcast(event);
                }
            }
            SessionEvent::BackendChanged {
                backend,
                capabilities,
            } => {
                let backend = convert::backend(backend);
                let capabilities = convert::capabilities(*capabilities);
                self.backend = backend.clone();
                self.capabilities = capabilities;
                self.sync_setup(session, &session.setup(), true, true);
                self.broadcast(ChatEvent::BackendChanged {
                    backend,
                    capabilities,
                });
                changed = true;
            }
            SessionEvent::TreeFilesChanged { .. } => {
                self.live.files_revision += 1;
                changed = true;
            }
            SessionEvent::QueueChanged => changed = true,
            SessionEvent::ModeResult {
                awaiting_review: false,
                ..
            }
            | SessionEvent::Side { .. }
            | SessionEvent::MaintenanceStart { .. }
            | SessionEvent::Agent(
                AgentEvent::TurnStart
                | AgentEvent::AgentStart
                | AgentEvent::AgentEnd { .. }
                | AgentEvent::TurnEnd { .. }
                | AgentEvent::MessageStart { .. }
                | AgentEvent::MessageEnd { .. },
            ) => {}
        }
        let mut deferred_nested = false;
        let mut deferred_job = false;
        if changed {
            self.broadcast_live();
        } else if job_changed {
            if self
                .last_job_broadcast
                .is_none_or(|t| t.elapsed() >= JOB_LIVE_THROTTLE)
            {
                self.broadcast_live();
            } else {
                deferred_job = true;
            }
        } else if nested_changed {
            if self
                .last_nested_broadcast
                .is_none_or(|t| t.elapsed() >= NESTED_LIVE_THROTTLE)
            {
                self.flush_nested();
            } else {
                deferred_nested = true;
            }
        }
        Applied {
            followup,
            deferred_nested,
            deferred_job,
        }
    }
}

/// What `RelayState::apply` asks of the relay once the state lock is released.
struct Applied {
    followup: Followup,
    /// A throttled nested-progress broadcast is pending.
    deferred_nested: bool,
    /// A throttled job progress broadcast is pending.
    deferred_job: bool,
}

/// Service work that follows a relay step; see `LiveSession::notify`.
#[derive(Default)]
struct Followup {
    /// The chat's index row may have changed.
    refresh: bool,
    /// The session may have become idle and unloadable.
    unload: bool,
    /// The latest completion observed by the relay, excluding aborts and synthetic fork ends.
    unseen_run_id: Option<String>,
}

fn completed_run_id(entry: &Entry) -> Option<&str> {
    match entry {
        Entry::RunEnd {
            run_id,
            outcome,
            reason,
            ..
        } if history::settled(*outcome, reason.as_deref()).is_some() => Some(run_id),
        _ => None,
    }
}

impl LiveSession {
    pub(super) async fn start(
        service: Weak<AxoService>,
        folder: PathBuf,
        session: Arc<axo::Session>,
        root_id: Option<String>,
        child_meta: Option<ChatChildMeta>,
        engine: Arc<super::engine::Engine>,
        (extension_owner, models): (SessionExtensions, Arc<axo_ai::Models>),
        diagnostics: Vec<String>,
    ) -> Arc<Self> {
        let id = session.id().to_owned();
        let attach = session.attach(None).await;
        let toolbox = convert::toolbox(&session, &folder);
        let replied = attach.missed.iter().any(|seq| {
            matches!(
                *seq.entry,
                Entry::Message {
                    message: AgentMessage::Llm(Message::Assistant(_)),
                    ..
                }
            )
        });
        let artifact_approvals = service
            .upgrade()
            .map(|s| s.share.pending_for_session(&id))
            .unwrap_or_default();
        let mut initial_state = RelayState::new(
            attach.missed,
            attach.live,
            diagnostics,
            toolbox,
            root_id.clone(),
            child_meta,
            &session,
            artifact_approvals,
        );
        initial_state.take_projection_change(&session);
        let live = Arc::new(Self {
            id,
            folder,
            root_id,
            pending_resume: AtomicBool::new(false),
            session,
            service: service.clone(),
            state: Mutex::new(initial_state),
            engine,
            extension_owner,
            models,
            relay: OnceLock::new(),
            tasks: tokio_util::task::TaskTracker::new(),
            maintenance_starts: watch::channel(0).0,
            pins: AtomicUsize::new(0),
            admitting: AtomicUsize::new(0),
            idle: Notify::new(),
            retired: AtomicBool::new(false),
            conversed: AtomicBool::new(false),
            titling: AtomicBool::new(replied),
            title_running: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&live);
        let session = live.session.clone();
        let relay = live.tasks.spawn(async move {
            let mut events = attach.events;
            let mut nested_flush: Option<tokio::time::Instant> = None;
            let mut job_flush: Option<tokio::time::Instant> = None;
            loop {
                let recv = tokio::select! {
                    biased;
                    () = async {
                        match job_flush {
                            Some(deadline) => tokio::time::sleep_until(deadline).await,
                            None => std::future::pending().await,
                        }
                    } => {
                        job_flush = None;
                        if let Some(live) = weak.upgrade() {
                            let mut state = live.state.lock();
                            if state.job_dirty {
                                state.broadcast_live();
                            }
                        }
                        continue;
                    }
                    () = async {
                        match nested_flush {
                            Some(deadline) => tokio::time::sleep_until(deadline).await,
                            None => std::future::pending().await,
                        }
                    } => {
                        nested_flush = None;
                        if let Some(live) = weak.upgrade() {
                            let mut state = live.state.lock();
                            if !state.nested_dirty.is_empty() {
                                state.flush_nested();
                            }
                        }
                        continue;
                    }
                    event = events.recv() => event,
                };
                match recv {
                    Ok(event) => {
                        let Some(live) = weak.upgrade() else {
                            break;
                        };
                        let event = event.as_ref();
                        let refresh_queue = match event {
                            SessionEvent::QueueChanged => true,
                            SessionEvent::Entry(seq) => match &*seq.entry {
                                // Pinned axo publishes durable entries, not QueueChanged,
                                // for delivery and successful withdrawals. Invalidate only:
                                // axo's current queue still owns the order and provenance.
                                Entry::SubmissionWithdrawn { submission_id, .. }
                                | Entry::Message {
                                    submission_id: Some(submission_id),
                                    ..
                                } => live
                                    .state
                                    .lock()
                                    .live
                                    .queue
                                    .iter()
                                    .any(|item| item.submission_id == *submission_id),
                                _ => false,
                            },
                            _ => false,
                        };
                        let queue = if refresh_queue {
                            // Skip copying missed entries; attach still builds the live snapshot.
                            let queued = session.attach(Some(u64::MAX)).await.live.queued;
                            Some(convert::queued(&queued))
                        } else {
                            None
                        };
                        let started = matches!(event, SessionEvent::MaintenanceStart { .. });
                        let compaction = match &event {
                            SessionEvent::Entry(seq) => live.landed(std::iter::once(seq)),
                            _ => None,
                        };
                        let (applied, projection_change) = {
                            let mut state = live.state.lock();
                            let is_stream_delta = matches!(
                                event,
                                SessionEvent::Agent(
                                    AgentEvent::MessageUpdate { .. }
                                        | AgentEvent::ToolExecutionUpdate { .. }
                                )
                            );
                            let applied = state.apply(event, &live.id, &live.session, queue);
                            // Stream deltas update recency, not title, membership or summary.
                            let projection_change =
                                !is_stream_delta && state.take_projection_change(&session);
                            (applied, projection_change)
                        };
                        if applied.deferred_job {
                            job_flush.get_or_insert_with(|| {
                                tokio::time::Instant::now() + JOB_LIVE_THROTTLE
                            });
                        } else if job_flush.is_some() && !live.state.lock().job_dirty {
                            job_flush = None;
                        }
                        if applied.deferred_nested {
                            nested_flush.get_or_insert_with(|| {
                                tokio::time::Instant::now() + NESTED_LIVE_THROTTLE
                            });
                        } else if nested_flush.is_some()
                            && live.state.lock().nested_dirty.is_empty()
                        {
                            nested_flush = None;
                        }
                        if let Some(anchor) = compaction {
                            if let Some(service) = service.upgrade() {
                                service.memory_capture(
                                    &live,
                                    MemoryCaptureTrigger::Compaction,
                                    anchor,
                                );
                            }
                        }
                        if let SessionEvent::Entry(seq) = event {
                            if let Entry::Message {
                                message: AgentMessage::Llm(Message::Assistant(reply)),
                                ..
                            } = &*seq.entry
                            {
                                if !matches!(
                                    reply.stop_reason,
                                    axo_ai::StopReason::Error | axo_ai::StopReason::Aborted
                                ) {
                                    live.auto_title();
                                }
                            }
                        }
                        if started {
                            live.maintenance_starts.send_modify(|starts| *starts += 1);
                        }
                        live.notify(projection_change, applied.followup);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let Some(live) = weak.upgrade() else {
                            break;
                        };
                        let last_seq = live.state.lock().entries.last().map(|seq| seq.seq);
                        let attach = session.attach(last_seq).await;
                        let compaction = live.landed(attach.missed.iter());
                        // Only the newest completion inside the gap can raise unread.
                        let unseen_run_id = attach
                            .missed
                            .iter()
                            .rev()
                            .find_map(|seq| completed_run_id(&seq.entry))
                            .map(str::to_owned);
                        let (maintaining, projection_change) = {
                            let mut state = live.state.lock();
                            state.entries.extend(attach.missed);
                            let entries = std::mem::take(&mut state.entries);
                            let mut rebuilt = RelayState::new(
                                entries,
                                attach.live,
                                std::mem::take(&mut state.extension_diagnostics),
                                std::mem::take(&mut state.toolbox),
                                live.root_id.clone(),
                                state.child_meta.clone(),
                                &session,
                                std::mem::take(&mut state.live.artifact_approvals),
                            );
                            for pending in &mut rebuilt.live.questions {
                                if let Some(previous) =
                                    state.live.questions.iter().find(|previous| {
                                        previous.call_id == pending.call_id
                                            && previous.blocks == pending.blocks
                                    })
                                {
                                    pending.deadline_ms = previous.deadline_ms;
                                }
                            }
                            rebuilt.subscribers = std::mem::take(&mut state.subscribers);
                            rebuilt.waiters = std::mem::take(&mut state.waiters);
                            rebuilt.job_watchers = std::mem::take(&mut state.job_watchers);
                            rebuilt.last_projection = state.last_projection.take();
                            // The missed durable entries may include the submission a caller is awaiting.
                            for seq in &rebuilt.entries {
                                if let Entry::Submission {
                                    request_id: Some(request_id),
                                    ..
                                } = &*seq.entry
                                {
                                    if let Some(waiter) = rebuilt.waiters.remove(request_id) {
                                        let _ = waiter.send(());
                                    }
                                }
                            }
                            let maintaining = rebuilt.live.maintenance.is_some();
                            let projection_change = rebuilt.take_projection_change(&session);
                            *state = rebuilt;
                            state.broadcast_snapshot(&live.id);
                            (maintaining, projection_change)
                        };
                        if let Some(anchor) = compaction {
                            if let Some(service) = service.upgrade() {
                                service.memory_capture(
                                    &live,
                                    MemoryCaptureTrigger::Compaction,
                                    anchor,
                                );
                            }
                        }
                        if maintaining {
                            live.maintenance_starts.send_modify(|starts| *starts += 1);
                        }
                        events = attach.events;
                        live.notify(
                            projection_change,
                            Followup {
                                refresh: true,
                                unload: true,
                                unseen_run_id,
                            },
                        );
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let _ = live.relay.set(relay.abort_handle());
        live
    }

    fn notify(&self, projection_changed: bool, followup: Followup) {
        let Followup {
            refresh,
            unload,
            unseen_run_id,
        } = followup;
        // `unload` covers every transition to idle (Activity) and every rebuild (Lagged).
        if unload {
            self.idle.notify_waiters();
        }
        if let Some(service) = self.service.upgrade() {
            if let (None, Some(run_id)) = (&self.root_id, unseen_run_id) {
                service.run_ended(&self.id, &run_id);
            }
            if projection_changed {
                let registered = service
                    .sessions
                    .lock()
                    .get(&self.id)
                    .is_some_and(|live| std::ptr::eq(Arc::as_ptr(live), self));
                if registered {
                    service.emit_active_work();
                }
            }
            if refresh {
                service.schedule_refresh(&self.folder);
            }
            if unload {
                service.maybe_unload(&self.id);
            }
        }
    }

    pub(super) fn refresh_extension_catalog(&self, diagnostics: Vec<String>) {
        let toolbox = convert::toolbox(&self.session, &self.folder);
        self.state
            .lock()
            .refresh_catalog(&self.session, Some((diagnostics, toolbox)));
    }

    pub(super) fn set_artifact_approvals(
        &self,
        approvals: Vec<axome_protocol::share::ChatArtifactApproval>,
    ) -> bool {
        let mut state = self.state.lock();
        state.live.artifact_approvals = approvals;
        state.broadcast_live();
        state.take_projection_change(&self.session)
    }

    pub(super) async fn release(&self) {
        if let Some(service) = self.service.upgrade().filter(|_| self.root_id.is_none()) {
            match service.owner_for_session(self).await {
                Ok(owner) => owner.detach(&self.id),
                Err(error) => {
                    tracing::error!(%error, session_id = %self.id, "could not detach extensions")
                }
            }
        }
        self.release_detached().await;
    }

    pub(super) async fn release_detached(&self) {
        if self.root_id.is_some() {
            self.detach_only().await;
        } else {
            self.shutdown().await;
        }
    }

    pub(super) fn abort_relay(&self) {
        self.retired.store(true, Ordering::Release);
        self.idle.notify_waiters();
        if let Some(relay) = self.relay.get() {
            relay.abort();
        }
        for (_, handle) in self.state.lock().job_watchers.drain() {
            handle.abort();
        }
    }

    async fn shutdown(&self) {
        self.abort_relay();
        self.session.shutdown().await;
        // Shutdown settles the run; the relay and prompt drivers must also release
        // their Session Arcs before the retirement barrier permits reopening its file.
        self.tasks.close();
        self.tasks.wait().await;
    }

    async fn detach_only(&self) {
        self.abort_relay();
        self.tasks.close();
        self.tasks.wait().await;
    }
    pub(super) fn subscribe(
        &self,
        attach_id: String,
        sink: EventSink<ChatEvent>,
    ) -> Result<(), ApiError> {
        let mut state = self.state.lock();
        sink(ChatEvent::Snapshot {
            state: Box::new(state.snapshot(&self.id)),
        })
        .map_err(ApiError::Internal)?;
        state.subscribers.retain(|(id, _)| id != &attach_id);
        state.subscribers.push((attach_id, sink));
        Ok(())
    }

    pub(super) fn unsubscribe(&self, attach_id: &str, sink: &EventSink<ChatEvent>) {
        let mut state = self.state.lock();
        // The id was re-registered by a newer stream; its subscriber and watcher stay.
        if state
            .subscribers
            .iter()
            .any(|(id, held)| id == attach_id && !same_sink(held, sink))
        {
            return;
        }
        state.subscribers.retain(|(id, _)| id != attach_id);
        if let Some(handle) = state.job_watchers.remove(attach_id) {
            handle.abort();
        }
    }

    pub(super) fn active_chat_item(&self) -> Option<axome_protocol::active_work::ActiveChatItem> {
        let state = self.state.lock();
        Some(axome_protocol::active_work::ActiveChatItem {
            session_id: self.id.clone(),
            folder_path: self.folder.to_string_lossy().into_owned(),
            title: state.active_title(&self.session)?.to_owned(),
            icon: state.live.icon.clone(),
            updated_at: state.updated_at,
            summary: state.summary(),
        })
    }

    pub(super) fn title(&self) -> Option<String> {
        self.state.lock().live.title.clone()
    }

    pub(super) fn is_listed(&self) -> bool {
        self.state.lock().active_title(&self.session).is_some()
    }

    pub(super) fn command_job(&self, job_id: &str) -> Option<u64> {
        self.state
            .lock()
            .live
            .jobs
            .iter()
            .find_map(|job| match &job.kind {
                ChatJobKind::Command { output, .. } | ChatJobKind::Script { output, .. }
                    if job.id == job_id =>
                {
                    Some(*output)
                }
                _ => None,
            })
    }

    pub(super) fn nested_calls(&self, root_call_id: &str) -> Vec<ChatNestedToolCall> {
        let state = self.state.lock();
        convert::nested_calls(&state.entries, &state.path, root_call_id)
    }

    pub(super) fn unwatch_job(&self, attach_id: &str) {
        if let Some(handle) = self.state.lock().job_watchers.remove(attach_id) {
            handle.abort();
        }
    }

    pub(super) async fn watch_command(
        self: &Arc<Self>,
        attach_id: String,
        job_id: String,
    ) -> Result<Option<ChatJobOutput>, ApiError> {
        self.unwatch_job(&attach_id);
        let Some(output) = self.session.job_output(&job_id) else {
            return Ok(None);
        };
        let mut rx = output.progress();
        let (progress, truncated, chunks, mut pending) = read_tail(&output).await?;
        if !progress.done {
            let should_watch = self
                .state
                .lock()
                .subscribers
                .iter()
                .any(|(id, _)| id == &attach_id);
            if should_watch {
                let weak = Arc::downgrade(self);
                let mut cursor = progress.bytes;
                let attach_clone = attach_id.clone();
                let handle = self
                    .tasks
                    .spawn(async move {
                        loop {
                            if rx.changed().await.is_err() {
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                            let next = *rx.borrow_and_update();
                            if next.bytes > cursor || next.done || next.capture_failed {
                                let (range, reset, chunk_truncated) =
                                    if next.bytes.saturating_sub(cursor) > MAX_JOB_SCROLLBACK_BYTES
                                    {
                                        (
                                            (next.bytes - MAX_JOB_SCROLLBACK_BYTES)..next.bytes,
                                            true,
                                            true,
                                        )
                                    } else {
                                        (
                                            cursor..next.bytes,
                                            false,
                                            next.bytes > MAX_JOB_SCROLLBACK_BYTES,
                                        )
                                    };
                                let Ok(raw) = output.read_chunks(range).await else {
                                    break;
                                };
                                cursor = next.bytes;
                                if reset {
                                    pending = None;
                                }
                                let chunks = decode_output(raw, &mut pending, reset, next.done);
                                let Some(live) = weak.upgrade() else {
                                    break;
                                };
                                let sink = live
                                    .state
                                    .lock()
                                    .subscribers
                                    .iter()
                                    .find(|(id, _)| id == &attach_clone)
                                    .map(|(_, sink)| Arc::clone(sink));
                                let Some(sink) = sink else {
                                    break;
                                };
                                if sink(ChatEvent::JobOutput {
                                    job_id: job_id.clone(),
                                    reset,
                                    output: ChatJobOutput {
                                        chunks,
                                        capture_failed: next.capture_failed,
                                        truncated: chunk_truncated,
                                        done: next.done,
                                    },
                                })
                                .is_err()
                                    || next.done
                                {
                                    break;
                                }
                            }
                        }
                    })
                    .abort_handle();
                let mut state = self.state.lock();
                if state.subscribers.iter().any(|(id, _)| id == &attach_id) {
                    if let Some(prev) = state.job_watchers.insert(attach_id, handle) {
                        prev.abort();
                    }
                } else {
                    handle.abort();
                }
            }
        }
        Ok(Some(ChatJobOutput {
            chunks,
            capture_failed: progress.capture_failed,
            truncated,
            done: progress.done,
        }))
    }
    /// Asks the session's model for a title and icon and saves them as generated.
    /// `auto` gives way to any name written while the request ran.
    async fn generate_title(&self, auto: bool) -> Result<(), ApiError> {
        let answer = self
            .session
            .side(super::title::request())
            .await
            .map_err(axo_error)?;
        let (name, icon) = super::title::parse(answer.value)
            .ok_or_else(|| ApiError::Internal("axo: the model returned no title".into()))?;
        if auto && !untitled(&self.session) {
            return Ok(());
        }
        self.session
            .set_info(Some(name), icon, axo::NameSource::Generated)
            .await
            .map(|_| ())
            .map_err(axo_error)
    }

    /// Titles a root chat on its first reply, when nobody has named it and `generateTitles` is on.
    fn auto_title(self: &Arc<Self>) {
        if self.root_id.is_some()
            || self.titling.swap(true, Ordering::AcqRel)
            || !untitled(&self.session)
        {
            return;
        }
        // Nobody awaits an automatic title; `spawn_title` logs its failure.
        let _ = self.spawn_title(true);
    }

    /// Runs `generate_title` on the tracker, so a dropped caller does not cancel the request, and
    /// pinned, so an unattached chat is not unloaded (which cancels it too) before it answers.
    /// Only one runs at a time.
    fn spawn_title(
        self: &Arc<Self>,
        auto: bool,
    ) -> Result<tokio::task::JoinHandle<Result<(), ApiError>>, ApiError> {
        let service = self
            .service
            .upgrade()
            .ok_or_else(|| ApiError::Internal("axo: the service is shutting down".into()))?;
        if self.title_running.swap(true, Ordering::AcqRel) {
            return Err(ApiError::InvalidArgument(
                "A title is already being generated".into(),
            ));
        }
        let live = self.clone();
        self.pin();
        Ok(self.tasks.spawn(async move {
            let held = super::Held {
                service: &service,
                live,
                admitted: false,
            };
            let result = if auto && !super::config::generate_titles(&service.dirs, &held.folder) {
                Ok(())
            } else {
                held.generate_title(auto).await
            };
            if let (true, Err(error)) = (auto, &result) {
                tracing::warn!(session = %held.id, %error, "automatic chat title failed");
            }
            held.title_running.store(false, Ordering::Release);
            result
        }))
    }

    /// Regenerates the title and icon on request, replacing a user's own.
    pub(super) async fn regenerate_title(self: &Arc<Self>) -> Result<(), ApiError> {
        if !self.state.lock().submitted {
            return Err(ApiError::InvalidArgument(
                "Send a message before generating a title".into(),
            ));
        }
        self.spawn_title(false)?
            .await
            .map_err(|error| ApiError::Internal(format!("axo title task failed: {error}")))?
    }

    pub(super) fn pin(&self) {
        self.pins.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn unpin(&self) {
        self.pins.fetch_sub(1, Ordering::AcqRel);
    }

    pub(super) fn admit(&self) {
        self.admitting.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn unadmit(&self) {
        self.admitting.fetch_sub(1, Ordering::AcqRel);
    }

    pub(super) fn conversed(&self) -> bool {
        self.conversed.load(Ordering::Acquire)
    }

    /// What memory needs from entries that landed: marks the session conversed when any is a
    /// user or assistant message, and returns the last compaction's anchor, if one landed.
    fn landed<'a>(
        &self,
        entries: impl DoubleEndedIterator<Item = &'a SeqEntry> + Clone,
    ) -> Option<Option<String>> {
        let exchange = |seq: &SeqEntry| {
            matches!(
                *seq.entry,
                Entry::Message {
                    message: AgentMessage::Llm(Message::User(_) | Message::Assistant(_)),
                    ..
                }
            )
        };
        if entries.clone().any(exchange) {
            self.conversed.store(true, Ordering::Release);
        }
        entries
            .rev()
            .find(|seq| matches!(*seq.entry, Entry::Compaction { .. }))
            .map(|seq| seq.entry.id().map(str::to_owned))
    }

    pub(super) fn busy(&self) -> bool {
        self.state.lock().busy()
    }

    pub(super) fn idle_and_unattached(&self) -> bool {
        self.pins.load(Ordering::Acquire) == 0 && {
            let state = self.state.lock();
            state.subscribers.is_empty() && !state.busy()
        }
    }

    /// A question, review, or artifact approval is waiting on the user.
    pub(super) fn awaits_user(&self) -> bool {
        let state = self.state.lock();
        !state.live.questions.is_empty()
            || !state.live.reviews.is_empty()
            || !state.live.artifact_approvals.is_empty()
    }

    /// No input is being admitted and neither the mirrored state nor axo's own flag shows
    /// work. Pins do not count: title generation pins without running anything.
    pub(super) fn idle_and_unadmitted(&self) -> bool {
        self.admitting.load(Ordering::Acquire) == 0 && !self.busy() && !self.session.is_running()
    }

    /// Resolves `true` once neither a run nor maintenance is active, `false` once the
    /// session is retired (its relay stopped, so idle would never be observed).
    pub(super) async fn wait_idle(&self) -> bool {
        loop {
            // Registered before checking, so a notification between check and await is kept.
            let mut notified = std::pin::pin!(self.idle.notified());
            notified.as_mut().enable();
            if self.retired.load(Ordering::Acquire) {
                return false;
            }
            {
                let state = self.state.lock();
                // axo's own flag too: the mirrored state lags it, and `compact` reserves against axo's.
                if !state.live.running
                    && state.live.maintenance.is_none()
                    && !self.session.is_running()
                {
                    return true;
                }
            }
            notified.await;
        }
    }

    /// The pending review `call_id`, if any.
    pub(super) fn review(&self, call_id: &str) -> Option<ChatReview> {
        self.state
            .lock()
            .live
            .reviews
            .iter()
            .find(|review| review.call_id == call_id)
            .cloned()
    }

    pub(super) fn broadcast_error(&self, message: String) {
        self.state.lock().broadcast(ChatEvent::Error { message });
    }

    /// Runs `task` on this session's tracker, so retirement waits for it before reopening.
    pub(super) fn track(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.tasks.spawn(task);
    }

    pub(super) fn tasks(&self) -> &tokio_util::task::TaskTracker {
        &self.tasks
    }
    pub(super) fn broadcast_closed(&self, message: String) {
        self.state.lock().broadcast(ChatEvent::Closed {
            message,
            missing: false,
        });
    }

    /// Registered handlers resolve only on completion. Built-ins may resolve when maintenance
    /// starts; its later failure reaches attachments as `ChatEvent::Error` via `MaintenanceEnd`.
    pub(super) async fn run_command(&self, command: axo::Command) -> Result<(), ApiError> {
        let started = (!matches!(command, axo::Command::Registered { .. }))
            .then(|| self.maintenance_starts.subscribe());
        let session = self.session.clone();
        let mut done = self
            .tasks
            .spawn(async move { session.run_command(command).await });
        // ponytail: another attachment's maintenance starting in the same instant also resolves this early, dropping this command's Busy error.
        let result = if let Some(mut started) = started {
            tokio::select! {
                biased;
                result = &mut done => result,
                Ok(()) = started.changed() => return Ok(()),
            }
        } else {
            done.await
        };
        result
            .map_err(|error| ApiError::Internal(format!("axo command task failed: {error}")))?
            .map_err(axo_error)
    }

    pub(super) async fn prompt(
        self: &Arc<Self>,
        request_id: String,
        parts: Vec<ChatPart>,
    ) -> Result<(), ApiError> {
        let input = convert::parts_from_wire(parts)?;
        let (submitted, mut submission) = oneshot::channel();
        self.state
            .lock()
            .waiters
            .insert(request_id.clone(), submitted);
        let (mut done, mut settled) = oneshot::channel();
        let live = self.clone();
        let driver_request_id = request_id.clone();
        self.tasks.spawn(async move {
            let session = live.session.clone();
            let submitted_request_id = driver_request_id.clone();
            let mut driver = tokio::spawn(async move {
                session
                    .prompt_with(PromptRequest {
                        input,
                        request_id: Some(submitted_request_id),
                    })
                    .await
            });
            let result = tokio::select! {
                result = &mut driver => result,
                _ = done.closed() => {
                    live.state.lock().waiters.remove(&driver_request_id);
                    driver.await
                }
            };
            live.state.lock().waiters.remove(&driver_request_id);
            let result = match result {
                Ok(result) => result.map(|_| ()).map_err(|error| {
                    let message = error.to_string();
                    (axo_error(error), Some(message))
                }),
                Err(error) => {
                    let message = error.to_string();
                    if let Some(service) = live.service.upgrade() {
                        service.crashed(&live.id, message.clone());
                    }
                    Err((
                        ApiError::Internal(format!("axo session stopped unexpectedly: {message}")),
                        None,
                    ))
                }
            };
            if let Err(Err((_, Some(message)))) = done.send(result) {
                live.state.lock().broadcast(ChatEvent::Error { message });
            }
        });
        tokio::select! {
            biased;
            result = &mut settled => {
                self.state.lock().waiters.remove(&request_id);
                result.map_err(|_| prompt_driver_stopped())?.map_err(|(error, _)| error)
            }
            result = &mut submission => {
                if result.is_err() {
                    return settled.await.map_err(|_| prompt_driver_stopped())?.map_err(|(error, _)| error);
                }
                // Close before checking a result already sent, so no later driver error is lost.
                settled.close();
                if let Ok(Err((_, Some(message)))) = settled.try_recv() {
                    self.state.lock().broadcast(ChatEvent::Error { message });
                }
                Ok(())
            }
        }
    }

    pub(super) fn select_branch_target(&self, entry_id: &str) -> Result<EntryId, ApiError> {
        let state = self.state.lock();
        if !state
            .entries
            .iter()
            .any(|seq| seq.entry.id() == Some(entry_id))
        {
            return Err(ApiError::NotFound(format!("axo entry {entry_id}")));
        }
        let mut descendants = HashSet::from([entry_id.to_owned()]);
        let mut target = None;
        for seq in &state.entries {
            if seq.entry.id().is_some_and(|id| descendants.contains(id))
                || seq
                    .entry
                    .parent_id()
                    .is_some_and(|id| descendants.contains(id))
            {
                if let Some(id) = seq.entry.id() {
                    descendants.insert(id.to_owned());
                    if !matches!(*seq.entry, Entry::Leaf { .. })
                        && target.as_ref().is_none_or(|(last, _)| *last < seq.seq)
                    {
                        target = Some((seq.seq, id.to_owned()));
                    }
                }
            }
        }
        target
            .map(|(_, id)| EntryId::from(id))
            .ok_or_else(|| ApiError::NotFound(format!("axo branch {entry_id}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_tracker_keeps_latest_120_cells_and_ignores_dropped_finish() {
        let mut tracker = NestedTracker::default();
        for i in 1..=130 {
            tracker.start(&format!("c{i}"), "read");
        }
        let progress = tracker.to_progress("root");
        assert_eq!(progress.total, 130);
        assert_eq!(progress.running, 130);
        assert_eq!(progress.cells.len(), MAX_STRIP_CELLS);
        assert!(progress
            .cells
            .iter()
            .all(|&c| c == ChatNestedCellState::Running));

        // Finishing a dropped call (#1) must not panic or alter any visible cell.
        tracker.finish("c1", true);
        let after_dropped = tracker.to_progress("root");
        assert_eq!(after_dropped.running, 129);
        assert_eq!(after_dropped.failed, 1);
        assert_eq!(after_dropped.cells, progress.cells);

        // Finishing the oldest still-visible call (#11) updates cell 0.
        tracker.finish("c11", false);
        let after_visible = tracker.to_progress("root");
        assert_eq!(after_visible.cells[0], ChatNestedCellState::Done);
        assert_eq!(after_visible.cells[1], ChatNestedCellState::Running);
    }

    #[test]
    fn growth_proportional_emit_caps_large_tool_arg_updates() {
        let mut open = OpenToolCall {
            id: "c1".into(),
            name: "codemode".into(),
            raw: String::new(),
            last_emit: None,
            emitted_len: 0,
        };
        let chunk = "a".repeat(100);
        let mut emits = 0usize;
        for _ in 0..2000 {
            open.raw.push_str(&chunk);
            let growth_ok =
                open.raw.len() < 4096 || open.raw.len() - open.emitted_len >= open.emitted_len / 16;
            if growth_ok {
                open.emitted_len = open.raw.len();
                emits += 1;
            }
        }
        assert!(emits < 150, "expected < 150 emits for 200 KB, got {emits}");
    }
}
