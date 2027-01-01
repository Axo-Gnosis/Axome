//! Chat wire model: axo session entries, live state and events as clients render them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One persisted session's tree, in journal order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTreeJournal {
    pub records: Vec<ChatTreeRecord>,
    /// `(target entry id, label)` in journal order; a later label for a target wins.
    pub labels: Vec<(String, String)>,
}

/// One journal entry with its raw (unbridged) parent link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTreeRecord {
    pub id: String,
    pub parent_id: Option<String>,
    pub kind: ChatTreeRecordKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatTreeRecordKind {
    /// Text blocks joined with a space, or the plain string content.
    User {
        text: String,
    },
    Assistant {
        blocks: Vec<ChatTreeAssistantBlock>,
    },
    /// Not shown (tool results, system messages, unknown entry types); children of a
    /// skipped entry belong to its nearest shown ancestor.
    Skipped,
    Compaction {
        tokens_before: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<ChatCompactionReason>,
    },
    BackendChange {
        from: ChatBackend,
        to: ChatBackend,
        #[serde(default)]
        seeded: bool,
    },
    ModelChange {
        provider: String,
        model_id: String,
    },
    /// `thinking_level_change`, `service_tier_change`, `agent_change` or `mode_change`.
    SetupChange {
        kind: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatTreeAssistantBlock {
    Text(String),
    Tool {
        name: String,
        arguments: serde_json::Value,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ChatThinking {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    Serialize,
    Deserialize,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ChatServiceTier {
    #[default]
    Standard,
    Flex,
    Fast,
    Ultrafast,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatModel {
    /// "provider/id" selector.
    pub selector: String,
    /// Stable provider id.
    pub provider: String,
    /// The provider's display name.
    pub provider_name: String,
    /// A display label for the service the provider reaches this model through, written by the
    /// server; `None` when it is the provider itself.
    pub via: Option<String>,
    /// The backend a session runs on with this model selected.
    pub backend: ChatBackend,
    /// The extension id that contributes the provider.
    pub origin: Option<String>,
    pub name: String,
    /// Supported levels, lowest first; `[Off]` without reasoning.
    pub thinking: Vec<ChatThinking>,
    pub service_tiers: BTreeMap<ChatServiceTier, f64>,
    pub context_window: u64,
    /// Accepts image input; text-only models get placeholders for images.
    pub images: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatModelRole {
    pub name: String,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatModelCatalog {
    /// Models of providers whose credentials resolve on the host, sorted by provider then name.
    pub models: Vec<ChatModel>,
    /// `default` first when configured, then explicit user roles in configured order.
    pub roles: Vec<ChatModelRole>,
    /// Resolved global `defaultModel` when it is in `models`.
    pub default_model: Option<String>,
    pub default_thinking: ChatThinking,
    pub default_service_tier: ChatServiceTier,
    /// Switching models carries the service tier over instead of returning to standard.
    pub keeps_service_tier: bool,
    /// Root personas available in this folder's catalog so the new-chat stage can render before attach.
    pub personas: Vec<ChatAgentInfo>,
    /// Resolved `axo.defaultAgent` when it names a root persona in `personas`.
    pub default_agent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatContent {
    Text {
        text: String,
    },
    Image {
        mime_type: String,
        /// Base64-encoded image bytes.
        data: String,
    },
}

/// Most decoded Content bytes one message may carry; mirrored by CONTENT_LIMIT in src/lib/features/chat/parts/parts.ts.
pub const MAX_CONTENT_BYTES: usize = 20 * 1024 * 1024;

/// One part of a user message, mirroring `axo::PromptPart` field for field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatPart {
    Text {
        text: String,
    },
    /// Pasted text; reaches the model like `Text`, drawn collapsed.
    Paste {
        text: String,
    },
    /// A file or directory reference: relative to the session cwd, absolute, `~`, or a scheme URL.
    File {
        path: String,
    },
    /// Bytes handed over (a pasted image, a file from outside the project). Input only:
    /// axo saves them under `local://` and stores `Saved` instead.
    Content {
        name: String,
        /// Base64-encoded bytes.
        bytes: String,
    },
    /// A file axo saved from `Content`.
    Saved {
        url: String,
        image: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatBlock {
    Text {
        text: String,
    },
    /// Redacted thinking has empty text.
    Thinking {
        text: String,
        redacted: bool,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: serde_json::Value,
        /// `true` while the model is still streaming arguments for this call.
        #[serde(default)]
        partial: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
    /// USD; null when any part of the usage has unknown pricing.
    pub cost: Option<f64>,
    /// The cost is what the provider billed, not a catalog estimate.
    #[serde(default)]
    pub cost_billed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatFailure {
    ProviderUnavailable,
    ModelBlocked,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatStopReason {
    Stop,
    Length,
    ToolUse,
    Error,
    Aborted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatRunOutcome {
    Done,
    Aborted,
    Failed,
    Interrupted,
}

/// One displayable entry on the session's active branch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatEntry {
    pub id: String,
    pub timestamp: String,
    pub body: ChatEntryBody,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatKiller {
    Model,
    Host,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatCommandExit {
    Exited { code: i32 },
    Signaled { signal: i32 },
    TimedOut { after_secs: f64 },
    Killed { by: ChatKiller },
    Aborted,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatTeamRef {
    pub id: String,
    pub member: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatDeliverable {
    Command {
        job_id: String,
        command: String,
        exit: Option<ChatCommandExit>,
        is_error: bool,
    },
    Script {
        job_id: String,
        label: String,
        call_id: String,
        calls: u32,
        failed_calls: u32,
        tool_counts: Vec<(String, u32)>,
        exit: Option<ChatCommandExit>,
        is_error: bool,
    },
    Child {
        job_id: String,
        agent: Option<String>,
        team: Option<ChatTeamRef>,
        note: bool,
        partial: bool,
        is_error: bool,
        text: String,
        value: Option<serde_json::Value>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatNotice {
    JobWake {
        jobs: Vec<String>,
        deliverables: Vec<ChatDeliverable>,
    },
    Mail {
        sender: String,
        text: String,
    },
    TurnBudget {
        text: String,
    },
    YieldNudge {
        text: String,
    },
    Host {
        text: String,
    },
    Extension {
        id: String,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatStepStatus {
    Pending,
    InProgress,
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatStepItem {
    pub title: String,
    pub status: ChatStepStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatEntryBody {
    /// `anchor`: where an edit of this message branches from (`None` = session start).
    /// `siblings`: ids of every user message with the same anchor (itself included), oldest first.
    /// `from`: set when an agent or extension submitted this input.
    /// `keywords`: names of the keywords that fired for this submission, first occurrence first.
    User {
        parts: Vec<ChatPart>,
        anchor: Option<String>,
        siblings: Vec<String>,
        from: Option<ChatSender>,
        keywords: Vec<String>,
        /// Client-supplied submission id (`chat_prompt` `requestId`), when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    Assistant {
        blocks: Vec<ChatBlock>,
        /// "provider/model" selector.
        model: String,
        service_tier: ChatServiceTier,
        thinking: Option<ChatThinking>,
        usage: ChatUsage,
        stop_reason: ChatStopReason,
        error: Option<String>,
        failure: Option<ChatFailure>,
        duration_ms: Option<u64>,
        /// Absent on replies recorded before axo stamped them.
        setup: Option<ChatReplySetup>,
    },
    ToolResult {
        call_id: String,
        tool_name: String,
        content: Vec<ChatContent>,
        details: Option<serde_json::Value>,
        is_error: bool,
        duration_ms: Option<u64>,
        deliverables: Vec<ChatDeliverable>,
    },
    /// A host message axo marks for display.
    Notice {
        notice: ChatNotice,
    },
    AgentChange {
        agent: Option<String>,
    },
    ModeChange {
        mode: Option<String>,
        /// The reviewed result whose acceptance ended the mode.
        accepted: Option<ChatAcceptedResult>,
    },
    ModelChange {
        model: String,
    },
    ThinkingChange {
        thinking: ChatThinking,
        service_tier: Option<ChatServiceTier>,
    },
    ServiceTierChange {
        service_tier: ChatServiceTier,
    },
    BackendChange {
        from: ChatBackend,
        to: ChatBackend,
        #[serde(default)]
        seeded: bool,
    },
    Compaction {
        summary: String,
        tokens_before: u64,
        /// `None` for checkpoints written before axo recorded why they ran.
        reason: Option<ChatCompactionReason>,
    },
    /// Blocks moved out of context into recoverable `out://` files (`/shake`, clearing).
    ContextMoved {
        blocks: u32,
    },
    /// Whole-list execution checklist snapshot emitted by `steps` or an ACP driver plan.
    Steps {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        steps: Vec<ChatStepItem>,
    },
    RunEnd {
        outcome: ChatRunOutcome,
        reason: Option<String>,
    },
}

/// Who submitted a user entry when it did not come directly from the user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatSender {
    Agent {
        name: Option<String>,
    },
    Extension {
        id: String,
    },
    Board {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team: Option<String>,
    },
}

/// Why a compaction checkpoint ran.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatCompactionReason {
    Manual,
    Threshold,
    Overflow,
    BackendSwitch,
    Fork,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatMaintenance {
    Compact,
    Shake,
    BackendSwitch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatToolRun {
    pub call_id: String,
    pub name: String,
    pub arguments: serde_json::Value,
    /// Latest partial output.
    pub output: Vec<ChatContent>,
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatQueueKind {
    Steer,
    FollowUp,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatQueued {
    pub submission_id: String,
    pub kind: ChatQueueKind,
    pub parts: Vec<ChatPart>,
    pub from: Option<ChatSender>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ChatAskBlock {
    Markdown {
        text: String,
    },
    Choice {
        id: String,
        question: String,
        #[serde(default)]
        optional: bool,
        options: Vec<ChatAskOption>,
        #[serde(default)]
        multi: bool,
    },
    Text {
        id: String,
        question: String,
        #[serde(default)]
        optional: bool,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(default)]
        prefill: Option<String>,
    },
    Number {
        id: String,
        question: String,
        #[serde(default)]
        optional: bool,
        #[serde(default)]
        integer: bool,
        #[serde(default)]
        min: Option<serde_json::Number>,
        #[serde(default)]
        max: Option<serde_json::Number>,
        #[serde(default)]
        default: Option<serde_json::Number>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatAskOption {
    pub value: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ChatAnswerValue {
    Text(String),
    Number(serde_json::Number),
    Many(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatAnswer {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<ChatAnswerValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatQuestions {
    pub call_id: String,
    pub blocks: Vec<ChatAskBlock>,
    pub deadline_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatRetry {
    pub attempt: u32,
    pub max_retries: u32,
    pub delay_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatStats {
    /// total_tokens of the last response on the active branch.
    pub context_tokens: u64,
    /// Current model's window; 0 when unknown.
    pub context_window: u64,
    pub context_trigger: Option<u64>,
    pub context_reserve: Option<u64>,
    /// Sums over every response in the session file.
    pub usage: ChatUsage,
    /// Root plus subagents; present only when the session has children.
    pub tree: Option<ChatUsage>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatJobStatus {
    Queued,
    Running,
    HelpersRunning,
    Finished,
    Failed,
    Interrupted,
}

impl ChatJobStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::HelpersRunning)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatPromotion {
    Async,
    Timer,
    Steer,
    Host,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatToolActivity {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatChildProgress {
    pub turns: u32,
    pub max_turns: u32,
    pub tools: Vec<ChatToolActivity>,
    #[serde(default)]
    pub waiting: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatChildMeta {
    pub label: String,
    pub agent: Option<String>,
    pub team: Option<ChatTeamRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatJobKind {
    Command {
        command: String,
        output: u64,
        promotion: Option<ChatPromotion>,
        ended_at: Option<i64>,
        exit: Option<ChatCommandExit>,
    },
    Script {
        label: String,
        output: u64,
        promotion: Option<ChatPromotion>,
        ended_at: Option<i64>,
        exit: Option<ChatCommandExit>,
    },
    Child {
        session_id: String,
        agent: Option<String>,
        model: String,
        team: Option<ChatTeamRef>,
        progress: Option<ChatChildProgress>,
        unread_mail: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatJob {
    pub id: String,
    pub status: ChatJobStatus,
    pub call_id: Option<String>,
    pub started_at: i64,
    /// Finished results waiting to be delivered to the agent.
    pub pending_results: u32,
    pub kind: ChatJobKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatToolExposure {
    Direct,
    Deferred,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSessionTool {
    pub name: String,
    pub summary: String,
    pub description: String,
    pub parameters: serde_json::Value,
    pub exposure: ChatToolExposure,
    pub promoted: bool,
    pub allowed_in_mode: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatOutputStream {
    Stdout,
    Stderr,
    Merged,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatOutputChunk {
    pub stream: ChatOutputStream,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatJobOutput {
    pub chunks: Vec<ChatOutputChunk>,
    pub capture_failed: bool,
    pub truncated: bool,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatLiveSummary {
    pub running: bool,
    /// Total fields across pending ask documents. None means no pending ask.
    pub pending_questions: Option<u32>,
    pub pending_reviews: u32,
    #[serde(default)]
    pub pending_artifact_approvals: u32,
    /// Committed assistant prose for the pending ask or review, if available.
    pub waiting_agent_text: Option<String>,
    pub active_commands: u32,
    pub active_children: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatNestedCellState {
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatNestedProgress {
    pub root_call_id: String,
    pub total: u32,
    pub running: u32,
    pub failed: u32,
    /// Per-tool call counts, first seen first.
    pub tool_counts: Vec<(String, u32)>,
    /// The latest 120 call states, oldest first. After an attach or a lag rebuild,
    /// calls that already finished precede the ones still running.
    pub cells: Vec<ChatNestedCellState>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatNestedToolCall {
    pub id: String,
    pub call_id: String,
    pub name: String,
    pub arguments: serde_json::Value,
    pub text: String,
    pub is_error: bool,
    pub duration_ms: Option<u64>,
    pub details: Option<serde_json::Value>,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatBackend {
    Native,
    Driven,
    Driver { driver: String },
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatCapabilities {
    pub can_compact: bool,
    pub can_shake: bool,
    pub can_navigate: bool,
    pub can_fork_leaf: bool,
    pub can_fork_at_entry: bool,
    pub can_fork_while_running: bool,
    pub can_switch_model: bool,
    pub can_switch_thinking: bool,
    pub can_switch_tier: bool,
    pub can_side: bool,
    #[serde(default)]
    pub can_steer_mid_turn: bool,
}

/// One request setup: what was picked (`ChatLive::selected`) or what requests run with (`ChatLive::effective`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSetup {
    /// The persona; `None` = Default.
    pub agent: Option<String>,
    pub mode: Option<String>,
    /// "provider/model" selector; `None` only for a read-only session with no recorded model.
    pub model: Option<String>,
    pub thinking: Option<ChatThinking>,
    /// The chosen tier.
    pub service_tier: Option<ChatServiceTier>,
    /// The tier `model` applies for that choice: the chosen one if supported, else standard.
    pub applied_service_tier: Option<ChatServiceTier>,
}

/// The persona and mode an assistant reply ran under.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatReplySetup {
    pub agent: Option<String>,
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatLive {
    pub title: Option<String>,
    /// Comma-separated icon name candidates, most specific first; the frontend resolves the first that exists.
    pub icon: Option<String>,
    pub running: bool,
    pub auto_paused: bool,
    pub maintenance: Option<ChatMaintenance>,
    /// What was last picked.
    pub selected: ChatSetup,
    /// What requests run with; differs from `selected` only until a run reaches its next request.
    pub effective: ChatSetup,
    pub tools: Vec<ChatToolRun>,
    #[serde(default)]
    pub nested_calls: Vec<ChatNestedProgress>,
    pub queue: Vec<ChatQueued>,
    pub questions: Vec<ChatQuestions>,
    pub retry: Option<ChatRetry>,
    pub stats: ChatStats,
    pub jobs: Vec<ChatJob>,
    /// Mode results awaiting review.
    pub reviews: Vec<ChatReview>,
    /// Artifact publish requests awaiting user approval.
    #[serde(default)]
    pub artifact_approvals: Vec<crate::share::ChatArtifactApproval>,
    /// Bumped when a file change is journaled in this session or a descendant.
    #[serde(default)]
    pub files_revision: u64,
    /// The models the session's driver advertises; empty on native sessions (the catalog is the list).
    pub available_models: Vec<ChatModel>,
    /// The thinking levels of the selected model.
    pub available_thinking: Vec<ChatThinking>,
}

/// A reviewed mode result the user accepted, recorded on the `mode_change` it ended.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatAcceptedResult {
    pub call_id: String,
    pub result: serde_json::Value,
}

/// A mode result awaiting review, mirroring `axo::PendingResult`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatReview {
    pub call_id: String,
    pub mode: String,
    pub result: serde_json::Value,
    /// The mode is marked `axome: { plan: true }`.
    pub plan: bool,
}

/// When a catalog command may run, mirroring `axo::CommandPolicy`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatCommandPolicy {
    /// Runs during a turn; takes effect from the next request.
    Alongside,
    /// Busy while a turn runs.
    WhenIdle,
    /// A skill: prompt text, sent through prompt, steer or follow-up.
    Queued,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatCommandKind {
    /// `parameters`: inlined JSON Schema object; `format: "model" | "entry"` mark semantic strings.
    Builtin { parameters: serde_json::Value },
    /// One free-text argument.
    Skill { argument_hint: Option<String> },
    /// Enters a mode; the rest of the message is its prompt.
    Mode { argument_hint: Option<String> },
    /// Registered handler with one free-text argument.
    Registered { argument_hint: Option<String> },
}

/// One entry of the session's command catalog, mirroring `axo::CommandInfo` JSON.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatCommand {
    pub name: String,
    pub description: String,
    pub policy: ChatCommandPolicy,
    pub origin: Option<String>,
    /// Hidden from `/` autocomplete and toolbox; still parses and runs when invoked directly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(flatten)]
    pub kind: ChatCommandKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSkillInfo {
    pub name: String,
    pub description: String,
    pub path: String,
    pub model_invocable: bool,
    pub argument_hint: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatAgentRunAs {
    Root,
    Subagent,
    Any,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatAgentInfo {
    pub name: String,
    pub description: String,
    pub team: bool,
    pub run_as: Option<ChatAgentRunAs>,
    pub model: Option<String>,
    pub tools: Option<Vec<String>>,
    pub bash_read_only: bool,
    pub max_turns: Option<u32>,
    pub structured_output: bool,
    pub members: Vec<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatModeInfo {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub model_invocable: bool,
    pub model: Option<String>,
    pub tools_allow: Option<Vec<String>>,
    pub tools_deny: Vec<String>,
    pub bash_read_only: bool,
    /// Where `write` and `edit` may write; `None` = unrestricted.
    pub writes: Option<Vec<String>>,
    pub result_reviewed: Option<bool>,
    pub path: Option<String>,
    /// The mode is marked `axome: { plan: true }`.
    pub plan: bool,
}

/// What follows accepting a reviewed plan.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatPlanThen {
    /// Nothing follows.
    Save,
    /// A new turn implements the plan.
    Work,
    /// The session compacts, then a new turn implements the plan.
    CompactWork,
}

/// The message that starts implementing the plan saved at `path`. The desktop composes the
/// same pair in `PlanReview.svelte`.
pub fn plan_work_parts(path: &str) -> Vec<ChatPart> {
    vec![
        ChatPart::Text {
            text: "Implement the plan in ".into(),
        },
        ChatPart::File { path: path.into() },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatKeywordInfo {
    pub name: String,
    pub description: String,
    pub requires_tools: Vec<String>,
    pub model: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatToolbox {
    pub skills: Vec<ChatSkillInfo>,
    pub agents: Vec<ChatAgentInfo>,
    pub modes: Vec<ChatModeInfo>,
    pub keywords: Vec<ChatKeywordInfo>,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatPromptSection {
    pub name: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatContextFile {
    pub path: String,
    pub content: String,
    pub nested: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatContextDetails {
    pub prompt: Vec<ChatPromptSection>,
    pub context_files: Vec<ChatContextFile>,
}

/// The session's `local://` files and the canonical directory they live in.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatLocalFiles {
    /// Canonical absolute path of the `local://` root, so callers can recognise ledger paths under it.
    pub root: String,
    pub files: Vec<ChatLocalFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatLocalFile {
    /// Relative to the `local://` root, `/`-separated.
    pub path: String,
    pub size: u64,
}

/// A keyword occurrence in composer text, in UTF-16 code units.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatKeywordMatch {
    pub name: String,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatState {
    pub session_id: String,
    pub entries: Vec<ChatEntry>,
    /// Blocks of the response being streamed; `None` when none is.
    pub streaming: Option<Vec<ChatBlock>>,
    pub live: ChatLive,
    pub commands: Vec<ChatCommand>,
    pub tool_origins: BTreeMap<String, String>,
    pub extension_diagnostics: Vec<String>,
    pub session_tools: Vec<ChatSessionTool>,
    pub toolbox: ChatToolbox,
    pub read_only: bool,
    /// Why a read-only chat cannot be resumed as it is; `None` for a Done chat or a subagent.
    pub blocked: Option<ChatBlocked>,
    pub is_child: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_meta: Option<ChatChildMeta>,
    pub backend: ChatBackend,
    pub capabilities: ChatCapabilities,
}

/// Why a chat opened read-only although it is not Done.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatBlocked {
    /// The chat's folder no longer exists.
    FolderMissing { path: String },
    /// The session could not be opened for work; `message` is the cause.
    OpenFailed { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatDelta {
    /// A response started: `streaming` becomes `Some(vec![])`.
    Start,
    /// Appends to block `index` (creating a text block when `index == blocks.len()`).
    Text { index: usize, text: String },
    /// Appends to block `index` (creating a thinking block when `index == blocks.len()`).
    Thinking { index: usize, text: String },
    /// Sets tool-call block `index`; `partial` is `true` until `ToolCallEnd`.
    ToolCall {
        index: usize,
        id: String,
        name: String,
        arguments: Option<serde_json::Value>,
        #[serde(default)]
        partial: bool,
    },
    /// Replaces running tool `call_id`'s output.
    ToolOutput {
        call_id: String,
        content: Vec<ChatContent>,
        details: Option<serde_json::Value>,
    },
    /// Replaces nested-call progress for one running root tool call.
    NestedProgress { progress: ChatNestedProgress },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatEvent {
    /// First event of every attach, and again whenever the active branch changes non-linearly.
    Snapshot {
        state: Box<ChatState>,
    },
    /// Appended to the active branch. An `Assistant` entry also ends `streaming`.
    Entry {
        entry: ChatEntry,
    },
    Live {
        live: Box<ChatLive>,
    },
    SessionTools {
        tools: Vec<ChatSessionTool>,
    },
    ExtensionCatalog {
        commands: Vec<ChatCommand>,
        tool_origins: BTreeMap<String, String>,
        diagnostics: Vec<String>,
        toolbox: ChatToolbox,
    },
    Delta {
        delta: ChatDelta,
    },
    Error {
        message: String,
    },
    /// The session switched execution backends in place.
    BackendChanged {
        backend: ChatBackend,
        capabilities: ChatCapabilities,
    },
    /// A mode or keyword asked for a selection the session could not apply mid-turn and kept the
    /// current one. `requested` is the selector (or "service tier"); `reason` is a full sentence.
    SelectionKept {
        requested: String,
        reason: String,
    },
    /// The stream ended for good; `missing` = the session does not exist.
    Closed {
        message: String,
        missing: bool,
    },
    /// Emitted by transports (never the Host) while a remote stream reconnects; a `Snapshot` follows.
    Reconnecting,
    JobOutput {
        job_id: String,
        reset: bool,
        output: ChatJobOutput,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatForkOutcome {
    Native,
    SeededExcerpt,
    SeededSummarized,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatForkInfo {
    pub session_id: String,
    /// The forked user message's parts, for the composer to edit and resubmit.
    pub editable: Option<Vec<ChatPart>>,
    pub outcome: ChatForkOutcome,
}

/// What a scheme URL shown in a chat names, resolved against the chat's session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatLinkTarget {
    /// A file or directory on the session's host (daemon-absolute for remote folders).
    File {
        path: String,
        is_dir: bool,
        #[serde(default)]
        read_only: bool,
    },
    /// Text a host scheme renders itself.
    Virtual { text: String },
    /// Not a scheme this session registers.
    Unhandled,
}

/// A snapshot blob and the session whose store holds it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatBlob {
    pub session_id: String,
    pub sha: String,
}

/// One file's net change over a set of recorded mutations in a session tree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatFileChange {
    /// Absolute host path.
    pub path: String,
    pub key: String,
    pub url: Option<String>,
    /// `Added`, `Modified` or `Deleted`.
    pub status: crate::file_diff::GitStatus,
    /// Absent when the file was created, or its earlier bytes were not captured.
    pub before: Option<ChatBlob>,
    /// Absent when the file was deleted.
    pub after: Option<ChatBlob>,
    pub binary: bool,
    pub omitted: bool,
    pub discontinuous: bool,
    pub additions: Option<usize>,
    pub deletions: Option<usize>,
    /// A command, not a file tool, made at least one of the mutations.
    pub observed: bool,
    /// At least one mutation came from a call that was cut short.
    pub unfinished: bool,
}

/// Root-session entry ids whose changes are netted together.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatChangeGroup {
    pub id: String,
    pub entries: Vec<String>,
}

/// What a session tree changed on disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatChanges {
    /// Net change per file over the whole session tree.
    pub session: Vec<ChatFileChange>,
    /// Net change per file for each requested group that has any, by group id.
    pub groups: BTreeMap<String, Vec<ChatFileChange>>,
}

// ---------------------------------------------------------------------------
// Agent Rooms & Coordination
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatBoardScope {
    Board,
    Team {
        owner_session_id: String,
        team_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatBoardSender {
    User,
    Agent { session_id: String, label: String },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatBoardMessageKind {
    Broadcast,
    Task,
    Message,
    Steer,
    FollowUp,
    Note,
    Result,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatBoardRecipientStatus {
    Queued,
    Delivered,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatBoardDelivery {
    pub session_id: String,
    pub label: String,
    pub status: ChatBoardRecipientStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatBoardTeamSummary {
    pub owner_session_id: String,
    pub team_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub member: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatBoardParticipant {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<ChatBoardTeamSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatBoardMessage {
    pub seq: u64,
    pub id: String,
    pub at_ms: i64,
    pub scope: ChatBoardScope,
    pub from: ChatBoardSender,
    pub kind: ChatBoardMessageKind,
    #[serde(default)]
    pub wake: Vec<String>,
    pub text: String,
    #[serde(default)]
    pub recipients: Vec<ChatBoardDelivery>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatBoardSnapshot {
    pub root_session_id: String,
    pub read_only: bool,
    pub participants: Vec<ChatBoardParticipant>,
    pub messages: Vec<ChatBoardMessage>,
    #[serde(default)]
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatBoardPage {
    pub messages: Vec<ChatBoardMessage>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatBoardEvent {
    Snapshot {
        snapshot: Box<ChatBoardSnapshot>,
    },
    Participant {
        participant: ChatBoardParticipant,
    },
    Message {
        message: ChatBoardMessage,
    },
    Receipt {
        message_id: String,
        session_id: String,
        status: ChatBoardRecipientStatus,
    },
    Closed {
        message: String,
        missing: bool,
    },
    Reconnecting,
}
