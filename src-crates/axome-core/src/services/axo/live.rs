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
use super::{axo_error, convert, AxoService};
use crate::{errors::ApiError, events::EventSink};

pub(super) const MAX_JOB_SCROLLBACK_BYTES: u64 = 128 * 1024;
const MAX_STRIP_CELLS: usize = 120;
const TOOL_ARG_DELTA_THROTTLE: std::time::Duration = std::time::Duration::from_millis(50);
const NESTED_LIVE_THROTTLE: std::time::Duration = std::time::Duration::from_millis(50);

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
    /// Woken whenever the relay may have gone idle, and on retirement.
    idle: Notify,
    /// Set when the relay stops; no idle notification follows.
    retired: AtomicBool,
    /// Set once a user or assistant message lands while this session is open;
    /// closing a chat that was only viewed must not run a memory capture.
    conversed: AtomicBool,
}

struct RelayState {
    entries: Vec<SeqEntry>,
    path: Vec<usize>,
    streaming: Option<Vec<ChatBlock>>,
    tool_arg_buffers: HashMap<usize, OpenToolCall>,
    nested_runs: BTreeMap<String, NestedTracker>,
    last_nested_broadcast: Option<tokio::time::Instant>,
    nested_dirty: BTreeSet<String>,
    live: ChatLive,
    commands: Vec<ChatCommand>,
    tool_origins: BTreeMap<String, String>,
    extension_diagnostics: Vec<String>,
    toolbox: ChatToolbox,
    session_tools: Vec<ChatSessionTool>,
    is_child: bool,
    subscribers: Vec<(String, EventSink<ChatEvent>)>,
    waiters: HashMap<String, oneshot::Sender<()>>,
    submitted: bool,
    context: Option<axo::ContextUsage>,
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
}

fn maintenance(kind: MaintenanceKind) -> ChatMaintenance {
    match kind {
        MaintenanceKind::Compact => ChatMaintenance::Compact,
        MaintenanceKind::Shake => ChatMaintenance::Shake,
        MaintenanceKind::BranchSummary => ChatMaintenance::BranchSummary,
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
        is_child: bool,
        session: &axo::Session,
    ) -> Self {
        let tools = session.tools();
        let tool_origins = convert::tool_origins(&tools);
        let session_tools = convert::session_tools(tools);
        let commands = session
            .commands()
            .into_iter()
            .map(convert::command)
            .collect();
        let path = convert::branch(&entries);
        let model = &snapshot.model;
        let context = snapshot.context;
        let has_children = entries
            .iter()
            .any(|s| matches!(s.entry, Entry::ChildStart { .. }))
            || snapshot
                .jobs
                .iter()
                .any(|j| matches!(j.kind, axo::JobKind::Child { .. }));
        let stats = convert::stats(
            &entries,
            &path,
            Self::selection_window(session, model),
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
            } = &entries[idx].entry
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
            model: Some(format!("{}/{}", model.provider, model.id)),
            thinking: convert::thinking_to_wire(snapshot.thinking),
            service_tier: convert::service_tier_to_wire(snapshot.service_tier),
            effective_service_tier: convert::service_tier_to_wire(
                model.effective_tier(snapshot.service_tier),
            ),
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
            agent: snapshot.agent,
            mode: snapshot.mode,
            effective_mode: snapshot.effective_mode,
            reviews: snapshot
                .pending_results
                .into_iter()
                .map(|result| chat_review(&modes, result.call_id, result.mode, result.result))
                .collect(),
        };
        let submitted = entries
            .iter()
            .any(|seq| matches!(seq.entry, Entry::Submission { .. }));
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
            live,
            commands,
            tool_origins,
            extension_diagnostics,
            toolbox,
            session_tools,
            is_child,
            subscribers: Vec::new(),
            waiters: HashMap::new(),
            submitted,
            context,
            tree_usage: snapshot.tree_usage,
            has_children,
            job_watchers: HashMap::new(),
            last_projection: None,
            updated_at: chrono::Utc::now().timestamp_millis(),
        }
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

    fn selection_window(session: &axo::Session, model: &axo_ai::Model) -> u64 {
        session
            .config()
            .settings
            .compaction
            .max_context
            .map_or(model.context_window, |cap| cap.min(model.context_window))
    }

    fn apply_selection(
        &mut self,
        thinking: axo_ai::ThinkingLevel,
        tier: axo_ai::ServiceTier,
        effective: axo_ai::ServiceTier,
        window: u64,
        force_stats: bool,
    ) -> bool {
        let thinking = convert::thinking_to_wire(thinking);
        let effective = convert::service_tier_to_wire(effective);
        let tier = convert::service_tier_to_wire(tier);
        let window_changed = self.live.stats.context_window != window;
        let changed = self.live.thinking != thinking
            || self.live.service_tier != tier
            || self.live.effective_service_tier != effective
            || window_changed;
        self.live.thinking = thinking;
        self.live.service_tier = tier;
        self.live.effective_service_tier = effective;
        if self.context.is_some_and(|context| context.window != window) || window_changed {
            self.context = None;
        }
        if window_changed || force_stats {
            self.refresh_stats(window);
        }
        changed
    }

    fn refresh_selection(&mut self, session: &axo::Session) -> bool {
        let model = session.model();
        let thinking = session.thinking();
        let tier = session.service_tier();
        let model_changed = self.live.model.as_deref().and_then(|s| s.split_once('/'))
            != Some((model.provider.as_str(), model.id.as_str()));
        if model_changed {
            self.live.model = Some(format!("{}/{}", model.provider, model.id));
        }
        let window = Self::selection_window(session, &model);
        let effective = model.effective_tier(tier);
        model_changed | self.apply_selection(thinking, tier, effective, window, false)
    }

    fn project_selection(&mut self, session: &axo::Session, models: &axo_ai::Models) {
        // Selection entries are published before axo updates its live getters.
        let (model, thinking, tier) = convert::selection(&self.entries, &self.path);
        let current = session.model();
        let same_model = model
            .as_deref()
            .and_then(|selector| selector.split_once('/'))
            == Some((current.provider.as_str(), current.id.as_str()));
        let registered = if same_model {
            None
        } else {
            model
                .as_deref()
                .and_then(|selector| super::engine::model(models, selector))
        };
        let definition = if same_model {
            Some(&current)
        } else {
            registered.as_deref()
        };
        let window = definition.map_or(0, |model| Self::selection_window(session, model));
        let effective = definition.map_or(axo_ai::ServiceTier::Standard, |model| {
            model.effective_tier(tier)
        });
        self.live.model = model;
        self.apply_selection(thinking, tier, effective, window, true);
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
        let commands = session
            .commands()
            .into_iter()
            .map(convert::command)
            .collect::<Vec<_>>();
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
            is_child: self.is_child,
        }
    }

    fn busy(&self) -> bool {
        self.live.running
            || self.live.maintenance.is_some()
            || !self.live.questions.is_empty()
            || !self.live.reviews.is_empty()
            || self.live.jobs.iter().any(|job| job.status.is_active())
    }

    fn summary(&self) -> ChatLiveSummary {
        let running = self.live.running || self.live.maintenance.is_some();
        let pending_questions = self.live.questions.len() as u32;
        let pending_reviews = self.live.reviews.len() as u32;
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
        });
        let changed = self.last_projection != projection;
        self.last_projection = projection;
        changed
    }

    fn broadcast(&mut self, event: ChatEvent) {
        self.updated_at = chrono::Utc::now().timestamp_millis();
        self.subscribers
            .retain(|(_, sink)| sink(event.clone()).is_ok());
    }

    fn broadcast_snapshot(&mut self, id: &str) {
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
        self.last_nested_broadcast = Some(tokio::time::Instant::now());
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

    // Returns (refresh, unload, deferred_nested); registry work must happen after releasing this lock.
    fn apply(
        &mut self,
        event: &SessionEvent,
        id: &str,
        session: &axo::Session,
        models: &axo_ai::Models,
        queue: Option<Vec<ChatQueued>>,
    ) -> (bool, bool, bool) {
        let mut refresh = false;
        let mut unload = false;
        let mut changed = false;
        let mut nested_changed = false;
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
                        seq.entry,
                        Entry::Leaf { .. } | Entry::ContextEdit { .. } | Entry::Compaction { .. }
                    );
                let at = self.entries.len();
                self.entries.push(seq.clone());
                if linear {
                    self.path.push(at);
                } else {
                    self.path = convert::branch(&self.entries);
                }
                let entry = &self.entries[at].entry;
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
                            refresh = true;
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
                    Entry::ModelChange { .. }
                    | Entry::ThinkingLevelChange { .. }
                    | Entry::ServiceTierChange { .. }
                        if linear =>
                    {
                        self.project_selection(session, models);
                    }
                    Entry::RunEnd { .. } => {
                        self.live.tools.clear();
                        self.prune_nested_runs();
                        self.streaming = None;
                        self.tool_arg_buffers.clear();
                        refresh = true;
                    }
                    Entry::SessionInfo { .. } => {
                        self.live.title = convert::title(&self.entries);
                        refresh = true;
                    }
                    Entry::ChildStart { .. } => {
                        self.has_children = true;
                        self.refresh_stats(self.live.stats.context_window);
                    }
                    Entry::AgentChange { agent, .. } => {
                        // The journaled name, not `session.agent()`: axo swaps the spec after appending.
                        self.live.agent = agent.clone();
                        self.refresh_catalog(session, None);
                    }
                    Entry::CustomMessage { custom_type, .. } if custom_type == "tool_catalog" => {
                        self.refresh_catalog(session, None);
                    }
                    Entry::ModelChange { .. }
                    | Entry::SubmissionWithdrawn { .. }
                    | Entry::ModeChange { .. }
                    | Entry::ThinkingLevelChange { .. }
                    | Entry::ServiceTierChange { .. }
                    | Entry::Usage { .. }
                    | Entry::Compaction { .. }
                    | Entry::BranchSummary { .. }
                    | Entry::Custom { .. }
                    | Entry::CustomMessage { .. }
                    | Entry::ContextEdit { .. }
                    | Entry::Label { .. }
                    | Entry::Leaf { .. }
                    | Entry::JobStart { .. }
                    | Entry::RunStart { .. }
                    | Entry::RunResumed { .. }
                    | Entry::NestedToolCall { .. }
                    | Entry::ScriptStore { .. }
                    | Entry::JobEnd { .. }
                    | Entry::Unknown(_) => {}
                }
                if !linear {
                    self.live.agent = session.agent().map(|agent| agent.name);
                    self.project_selection(session, models);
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
                    unload = true;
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
                unload = true;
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
                if let Some(pos) = self.live.jobs.iter().position(|j| j.id == info.id) {
                    self.live.jobs[pos] = job;
                } else {
                    self.live.jobs.push(job);
                }
                if !active {
                    unload = true;
                }
                self.prune_nested_runs();
                changed = true;
            }
            SessionEvent::JobGone { id } => {
                self.live.jobs.retain(|j| j.id != *id);
                self.prune_nested_runs();
                changed = true;
                unload = true;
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
                match self
                    .live
                    .reviews
                    .iter_mut()
                    .find(|r| r.call_id == review.call_id)
                {
                    Some(slot) => *slot = review,
                    None => self.live.reviews.push(review),
                }
                changed = true;
            }
            SessionEvent::ModeResultResolved { call_id, .. } => {
                let before = self.live.reviews.len();
                self.live.reviews.retain(|r| r.call_id != *call_id);
                changed = before != self.live.reviews.len();
                unload = true;
            }
            SessionEvent::Context(ctx) => {
                changed |= self.refresh_selection(session);
                // A context event may still describe the model a newer selection just replaced.
                if ctx.window == self.live.stats.context_window && self.context != Some(*ctx) {
                    self.context = Some(*ctx);
                    self.refresh_stats(ctx.window);
                    changed = true;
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
            SessionEvent::Mode { mode } => {
                changed |= self.live.mode != *mode;
                self.live.mode = mode.clone();
                changed |= self.refresh_selection(session);
            }
            // Tool allowance follows the effective mode, which changes at a request boundary.
            SessionEvent::EffectiveMode { mode } => {
                self.live.effective_mode = mode.clone();
                self.refresh_catalog(session, None);
                changed = true;
            }
            SessionEvent::QueueChanged => changed = true,
            SessionEvent::Agent(AgentEvent::TurnStart) => {
                changed |= self.refresh_selection(session);
            }
            SessionEvent::ModeResult {
                awaiting_review: false,
                ..
            }
            | SessionEvent::MaintenanceStart { .. }
            | SessionEvent::Agent(
                AgentEvent::AgentStart
                | AgentEvent::AgentEnd { .. }
                | AgentEvent::TurnEnd { .. }
                | AgentEvent::MessageStart { .. }
                | AgentEvent::MessageEnd { .. },
            ) => {}
        }
        let mut deferred_nested = false;
        if changed {
            self.broadcast_live();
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
        (refresh, unload, deferred_nested)
    }
}

impl LiveSession {
    pub(super) async fn start(
        service: Weak<AxoService>,
        folder: PathBuf,
        session: Arc<axo::Session>,
        root_id: Option<String>,
        engine: Arc<super::engine::Engine>,
        (extension_owner, models): (SessionExtensions, Arc<axo_ai::Models>),
        diagnostics: Vec<String>,
    ) -> Arc<Self> {
        let id = session.id().to_owned();
        let is_child = root_id.is_some();
        let attach = session.attach(None).await;
        let toolbox = convert::toolbox(&session, &folder);
        let mut initial_state = RelayState::new(
            attach.missed,
            attach.live,
            diagnostics,
            toolbox,
            is_child,
            &session,
        );
        initial_state.take_projection_change(&session);
        let live = Arc::new(Self {
            id,
            folder,
            root_id,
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
            idle: Notify::new(),
            retired: AtomicBool::new(false),
            conversed: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&live);
        let session = live.session.clone();
        let relay = live.tasks.spawn(async move {
            let mut events = attach.events;
            let mut nested_flush: Option<tokio::time::Instant> = None;
            loop {
                let recv = tokio::select! {
                    biased;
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
                            SessionEvent::Entry(seq) => match &seq.entry {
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
                        let (refresh, unload, projection_change, deferred_nested) = {
                            let mut state = live.state.lock();
                            let is_stream_delta = matches!(
                                event,
                                SessionEvent::Agent(
                                    AgentEvent::MessageUpdate { .. }
                                        | AgentEvent::ToolExecutionUpdate { .. }
                                )
                            );
                            let (refresh, unload, deferred_nested) =
                                state.apply(event, &live.id, &live.session, &live.models, queue);
                            // Stream deltas update recency, not title, membership or summary.
                            let projection_change =
                                !is_stream_delta && state.take_projection_change(&session);
                            (refresh, unload, projection_change, deferred_nested)
                        };
                        if deferred_nested {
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
                        if started {
                            live.maintenance_starts.send_modify(|starts| *starts += 1);
                        }
                        live.notify(projection_change, refresh, unload);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let Some(live) = weak.upgrade() else {
                            break;
                        };
                        let last_seq = live.state.lock().entries.last().map(|seq| seq.seq);
                        let attach = session.attach(last_seq).await;
                        let compaction = live.landed(attach.missed.iter());
                        let (maintaining, projection_change) = {
                            let mut state = live.state.lock();
                            state.entries.extend(attach.missed);
                            let entries = std::mem::take(&mut state.entries);
                            let mut rebuilt = RelayState::new(
                                entries,
                                attach.live,
                                std::mem::take(&mut state.extension_diagnostics),
                                std::mem::take(&mut state.toolbox),
                                live.root_id.is_some(),
                                &session,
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
                                } = &seq.entry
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
                        live.notify(projection_change, true, true);
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let _ = live.relay.set(relay.abort_handle());
        live
    }

    fn notify(&self, projection_changed: bool, refresh: bool, unload: bool) {
        // `unload` covers every transition to idle (Activity) and every rebuild (Lagged).
        if unload {
            self.idle.notify_waiters();
        }
        if let Some(service) = self.service.upgrade() {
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

    pub(super) fn unsubscribe(&self, attach_id: &str, only: Option<&EventSink<ChatEvent>>) {
        let mut state = self.state.lock();
        // The id was re-registered by a newer stream; its subscriber and watcher stay.
        let replaced = only.is_some_and(|sink| {
            state
                .subscribers
                .iter()
                .any(|(id, held)| id == attach_id && !same_sink(held, sink))
        });
        if replaced {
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
                ChatJobKind::Command { artifact, .. } | ChatJobKind::Script { artifact, .. }
                    if job.id == job_id =>
                {
                    Some(*artifact)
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
    pub(super) fn pin(&self) {
        self.pins.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn unpin(&self) {
        self.pins.fetch_sub(1, Ordering::AcqRel);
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
                seq.entry,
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
            .find(|seq| matches!(seq.entry, Entry::Compaction { .. }))
            .map(|seq| seq.entry.id().map(str::to_owned))
    }

    pub(super) fn idle_and_unattached(&self) -> bool {
        self.pins.load(Ordering::Acquire) == 0 && {
            let state = self.state.lock();
            state.subscribers.is_empty() && !state.busy()
        }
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
                result.map_err(|_| ApiError::Internal("axo prompt driver stopped".into()))?.map_err(|(error, _)| error)
            }
            result = &mut submission => {
                if result.is_err() {
                    return settled.await.map_err(|_| ApiError::Internal("axo prompt driver stopped".into()))?.map_err(|(error, _)| error);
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
                    if !matches!(seq.entry, Entry::Leaf { .. })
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
