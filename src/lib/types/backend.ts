// Typed interfaces for the Rust backend IPC responses.
// Keep in sync with types in src-crates/axome-protocol/src/.

export type TerminalIdentity = { type: 'shell'; preset?: string | null } | { type: 'task'; taskId: string }

export interface PtyEvent {
  type: 'started' | 'exit' | 'error' | 'synced'
  run_id: string
  pid?: number | null
  code?: number | null
  message?: string
  exited?: boolean
}

export interface FilePathChangedPayload {
  oldPath: string
  newPath: string
  folderPath: string
}

export interface FileDeletedPayload {
  filePath: string
}

export type OpenTarget =
  /** A raw `axome://<machine>/<path>` link, parsed by `parseWorkspaceLink`. */
  | { type: 'link'; url: string }
  | { type: 'folder'; folder_path: string }
  /** `path` is absolute; `folder_path` is the suggested owning pane. */
  | { type: 'file'; folder_path: string; path: string }

export interface FolderInfo {
  path: string
  name: string
}

export interface PathRoot {
  kind: 'home' | 'volume'
  label: string
  path: string
}

export interface FolderEntry {
  name: string
  path: string
  is_dir: boolean
}

export interface RelayConfig {
  url: string
  token?: string
  tokenFile?: string
  pin?: string
  quicPort?: number
}

export interface RelayView {
  url: string
  pin: string | null
  hasToken: boolean
  quicPort: number | null
  managed: boolean
  home: boolean
  connected: boolean
  error: string | null
}

export interface RelayProbe {
  trusted: boolean
  pin: string | null
}

export interface ServerConfigView {
  machineId: string
  machineName: string
  listen: string
  network: boolean
  coordinator: boolean
  configPath: string
  writable: boolean
  listenOverridden: boolean
  restartRequired: boolean
  relays: RelayView[]
}

export interface AppRuntimeInfo {
  name: string
  version: string
  memory_bytes: number | null
  app_cpu_time_ticks: number | null
  system_cpu_time_ticks: number | null
  thread_count: number | null
  file_descriptor_count: number | null
}

export interface ActiveChatItem {
  sessionId: string
  folderPath: string
  title: string
  icon: string | null
  updatedAt: number
  summary: ChatLiveSummary
}

export interface ActiveTerminalItem {
  runId: string
  folderPath: string
  kind: TerminalIdentity
  startedAt: number
}

export interface ActiveWorkSnapshot {
  chats: ActiveChatItem[]
  terminals: ActiveTerminalItem[]
}

/** A finished run kept until closed. `finishedAt` is epoch milliseconds. */
export interface CompletedTerminalItem {
  runId: string
  folderPath: string
  finishedAt: number
  kind: TerminalIdentity
  exitCode: number | null
  outputAvailable: boolean
}

export interface LastMessage {
  role: 'user' | 'agent'
  text: string
}

export interface ChatRow {
  sessionId: string
  folderPath: string
  folderExists: boolean
  title: string | null
  icon: string | null
  lastMessage: LastMessage | null
  messageCount: number | null
  updatedAt: string | null
  model: string | null
  done: boolean
  /** The completion the user has not seen yet. */
  unseenRunId: string | null
  lastRun: ChatRunSummary | null
}

export interface ProjectRow {
  folderPath: string
  pinned: boolean
  openedAt: string
  dismissedAt: string | null
  exists: boolean
}

export interface ChatRunSummary {
  runId: string
  outcome: 'done' | 'failed' | 'interrupted'
  detail: string | null
}

export interface ChatList {
  chats: ChatRow[]
  refreshing: boolean
}

/** The chat a move created. The original is Done unless `sourceOpen` says why not. */
export interface ChatMoved {
  folderPath: string
  sessionId: string
  sourceOpen: string | null
}

export type ChatThinking = 'off' | 'minimal' | 'low' | 'medium' | 'high' | 'xhigh' | 'max'
export type ChatServiceTier = 'standard' | 'flex' | 'fast' | 'ultrafast'

export interface ChatModel {
  selector: string
  /** Stable provider id. */
  provider: string
  providerName: string
  /** The service the provider reaches this model through, when it is not the provider itself; a server-written label. */
  via: string | null
  /** The extension that contributes the provider. */
  origin: string | null
  /** The session backend a chat on this model runs on. */
  backend: ChatBackend
  name: string
  thinking: ChatThinking[]
  serviceTiers: Partial<Record<ChatServiceTier, number>>
  contextWindow: number
  /** Accepts image input. */
  images: boolean
}

export type AxoCredentialSource =
  | { kind: 'config' }
  | { kind: 'apiKey' }
  | { kind: 'oauth' }
  | { kind: 'env'; name: string }
  | { kind: 'external'; label: string }

export interface AxoAccountUsage {
  plan: string | null
  account: string | null
  limits: AxoUsageLimit[]
  fetchedAt: number | null
  observedAt: number | null
}

export interface AxoUsageLimit {
  id: string
  label: string
  used: number | null
  /** Unsigned decimal string so large counts are preserved exactly. */
  remaining?: string | null
  resetsAt: number | null
  windowMs: number | null
  model: string | null
  spend: AxoUsageSpend | null
}

interface AxoUsageSpend {
  used: number
  limit: number | null
  currency: string
}

interface AxoKeyAuth {
  /** Environment variables checked in order. */
  env: string[]
  /** The provider also runs without a key. */
  optional: boolean
}

/** How a provider can sign in; all absent means it needs no credential. */
interface AxoAuthMethods {
  key: AxoKeyAuth | null
  login: boolean
  external: boolean
}

type AxoAuthState = 'signedIn' | 'signedOut' | 'notNeeded'

/** What the host may offer now. */
interface AxoAuthActions {
  setKey: boolean
  login: boolean
  logout: boolean
}

export interface AxoProvider {
  id: string
  name: string
  via: string | null
  origin: string | null
  originProject: boolean
  hides: AxoHiddenProvider | null
  methods: AxoAuthMethods
  state: AxoAuthState
  /** Where the credential a request would use comes from; null unless signed in. */
  source: AxoCredentialSource | null
  actions: AxoAuthActions
  /** A local credential resolution failure; never proof a server refused a token. */
  problem: string | null
  supportsUsage: boolean
  /** Backed by an external session driver rather than a native provider. */
  driver: boolean
  /** All known models, including those a policy blocks. */
  models: number
  /** Models the policy admits. */
  shown: number
  /** Origins of the policy layers that block the whole provider. */
  blockedBy: string[]
}

/** One of a provider's models, blocked or not, for the Providers page. */
export interface AxoProviderModel {
  selector: string
  id: string
  name: string
  contextWindow: number
  /** Origins of the policy layers that block it; empty when admitted. */
  blockedBy: string[]
  /** Why a tick cannot show it; null when its tick decides. */
  lock: AxoModelLock | null
}

/**
 * Why a tick cannot show a model: `foreign` another policy layer blocks it (see `blockedBy`),
 * `blocked` a block regex matches, `excluded` an allow regex list it must pass leaves it out.
 */
type AxoModelLock = 'foreign' | 'blocked' | 'excluded'

export type AxoModelRuleSide = 'allow' | 'block'
/** `add` appends unless already listed; `remove` drops every copy. */
export type AxoModelRuleOp = 'add' | 'remove'

/** Validation and match counts for regex rules over one scope's models. */
export interface AxoModelRulePreview {
  /** Per requested pattern, in order: why it is invalid, if it is. */
  errors: (string | null)[]
  /** Per requested pattern, in order: its matches; null when invalid. */
  matches: (number | null)[]
  /** Models any valid pattern matches. */
  union: number
}

export interface AxoModelsFile {
  path: string
  error: string | null
}

export interface AxoProvidersPayload {
  providers: AxoProvider[]
  policyRules: AxoModelPolicyRulesWire
  modelsFile: AxoModelsFile
  /** The host's pi bridge; project views share it. */
  pi: AxoPiStatus
  /** The host's Antigravity (`agy acp`) bridge; project views share it. */
  agy: AxoAgyStatus
}

export type AxoAgyBinaryPolicy = 'auto' | 'systemOnly' | 'managedOnly'
export type AxoAgyCredentials = 'shared' | 'separate'
export type AxoAgyState = 'off' | 'installing' | 'ready' | 'failed'
export type AxoAgyBinarySource = 'system' | 'managed'

export interface AxoAgyStatus {
  enabled: boolean
  binary: AxoAgyBinaryPolicy
  credentials: AxoAgyCredentials
  state: AxoAgyState
  version: string | null
  source: AxoAgyBinarySource | null
  path: string | null
  error: string | null
}

export interface AxoAgySettings {
  enabled: boolean
  binary: AxoAgyBinaryPolicy
  credentials: AxoAgyCredentials
}

export type AxoPiCredentials = 'shared' | 'separate'
type AxoPiState = 'off' | 'starting' | 'running' | 'failed'

export interface AxoPiStatus {
  enabled: boolean
  credentials: AxoPiCredentials
  state: AxoPiState
  /** pi's credential directory exists (not proof of a login). */
  setUp: boolean
  error: string | null
}

export type AxoPiMethod = 'oauth' | 'apiKey'

interface AxoPiSignInMethod {
  method: AxoPiMethod
  label: string
}

/** A provider pi can sign in to; `provider` is pi's id, without the `pi-` prefix. */
export interface AxoPiSignInOption {
  provider: string
  name: string
  methods: AxoPiSignInMethod[]
}

export interface AxoLoginStarted {
  loginId: string
}

type AxoLoginQuestion = { id: number; message: string } & (
  | { kind: 'prompt'; placeholder: string | null; secret: boolean }
  | { kind: 'select'; options: { id: string; label: string }[] }
)

export interface AxoLoginView {
  url: { url: string; instructions: string | null } | null
  deviceCode: { userCode: string; verificationUrl: string; expiresInSeconds: number | null } | null
  progress: string | null
  question: AxoLoginQuestion | null
}

export type AxoLoginStatus =
  { state: 'pending'; view: AxoLoginView } | { state: 'done' } | { state: 'failed'; message: string }

export interface AxoKeywordInfo {
  name: string
  description: string
}

export interface AxoSearchProviderStatus {
  id: string
  label: string
  requiresKey: boolean
  env: string[]
  configured: boolean
  source: AxoCredentialSource | null
}

interface AxoDocsSourceInfo {
  key: string
  kind: string
  docPath: string
  sections: number
  stale: boolean
}

export interface AxoSearchEngine {
  id: string
  label: string
}

export interface AxoWebToolsStatusPayload {
  searchProviders: AxoSearchProviderStatus[]
  searchEngines: AxoSearchEngine[]
  docsSources: AxoDocsSourceInfo[]
  cacheBytes: number
}

export interface ChatModelRole {
  name: string
  model: string | null
}

export interface ChatModelCatalog {
  models: ChatModel[]
  roles: ChatModelRole[]
  defaultModel: string | null
  defaultThinking: ChatThinking
  defaultServiceTier: ChatServiceTier
  /** Switching models carries the service tier over instead of returning to standard. */
  keepsServiceTier: boolean
  /** Root personas available in this folder's catalog so the new-chat stage renders before attach. */
  personas: ChatAgentInfo[]
  /** Resolved `axo.defaultAgent` when it names a root persona in `personas`. */
  defaultAgent: string | null
}

export type ChatContent = { type: 'text'; text: string } | { type: 'image'; mimeType: string; data: string }

export type ChatBlock =
  | { type: 'text'; text: string }
  | { type: 'thinking'; text: string; redacted: boolean }
  | { type: 'toolCall'; id: string; name: string; arguments: unknown; partial: boolean }

export interface ChatUsage {
  input: number
  output: number
  cacheRead: number
  cacheWrite: number
  totalTokens: number
  cost: number | null
  /** The cost is what the provider billed, not a catalog estimate. */
  costBilled: boolean
}

type ChatStopReason = 'stop' | 'length' | 'toolUse' | 'error' | 'aborted'
type ChatRunOutcome = 'done' | 'aborted' | 'failed' | 'interrupted'

export interface ChatEntry {
  id: string
  timestamp: string
  body: ChatEntryBody
}

/** One part of a user message, mirroring `axo::PromptPart`. `content` is input only; axo stores it as `saved`. */
export type ChatPart =
  | { type: 'text'; text: string }
  | { type: 'paste'; text: string }
  | { type: 'file'; path: string }
  | { type: 'content'; name: string; /** Base64. */ bytes: string }
  | { type: 'saved'; url: string; image: boolean }

type ChatKiller = 'model' | 'host'

export type ChatCommandExit =
  | { type: 'exited'; code: number }
  | { type: 'signaled'; signal: number }
  | { type: 'timedOut'; afterSecs: number }
  | { type: 'killed'; by: ChatKiller }
  | { type: 'aborted' }
  | { type: 'interrupted' }

interface ChatTeamRef {
  id: string
  member: string
  name: string | null
}

export type ChatDeliverable =
  | {
      kind: 'command'
      jobId: string
      command: string
      exit: ChatCommandExit | null
      isError: boolean
    }
  | {
      kind: 'script'
      jobId: string
      label: string
      callId: string
      calls: number
      failedCalls: number
      toolCounts: [string, number][]
      exit: ChatCommandExit | null
      isError: boolean
    }
  | {
      kind: 'child'
      jobId: string
      agent: string | null
      team: ChatTeamRef | null
      note: boolean
      partial: boolean
      isError: boolean
      text: string
      value: unknown | null
    }

export type ChatNotice =
  | { kind: 'jobWake'; jobs: string[]; deliverables: ChatDeliverable[] }
  | { kind: 'mail'; sender: string; text: string }
  | { kind: 'turnBudget'; text: string }
  | { kind: 'yieldNudge'; text: string }
  | { kind: 'host'; text: string }
  | { kind: 'extension'; id: string; text: string }

/** Who submitted a user entry when it did not come directly from the user. */
type ChatSender =
  { kind: 'agent'; name: string | null } | { kind: 'extension'; id: string } | { kind: 'board'; team?: string | null }

/** Why a request failed, when Axome renders it specially. */
type ChatFailure = 'providerUnavailable' | 'modelBlocked'

export type ChatEntryBody =
  | {
      kind: 'user'
      parts: ChatPart[]
      anchor: string | null
      siblings: string[]
      from: ChatSender | null
      /** Names of the keywords that fired for this submission, first occurrence first. */
      keywords: string[]
      /** Client-supplied submission id (`chat_prompt` `requestId`), when present. */
      requestId?: string | null
    }
  | {
      kind: 'assistant'
      blocks: ChatBlock[]
      model: string
      serviceTier: ChatServiceTier
      thinking: ChatThinking | null
      usage: ChatUsage
      stopReason: ChatStopReason
      error: string | null
      failure: ChatFailure | null
      durationMs: number | null
      /** Absent on replies recorded before axo stamped them. */
      setup: ChatReplySetup | null
    }
  | {
      kind: 'toolResult'
      callId: string
      toolName: string
      content: ChatContent[]
      details: unknown | null
      isError: boolean
      deliverables: ChatDeliverable[]
      durationMs: number | null
    }
  | { kind: 'notice'; notice: ChatNotice }
  | { kind: 'modelChange'; model: string }
  | { kind: 'thinkingChange'; thinking: ChatThinking; serviceTier: ChatServiceTier | null }
  | { kind: 'serviceTierChange'; serviceTier: ChatServiceTier }
  | { kind: 'agentChange'; agent: string | null }
  | { kind: 'modeChange'; mode: string | null; accepted: { callId: string; result: unknown } | null }
  | { kind: 'backendChange'; from: ChatBackend; to: ChatBackend; seeded: boolean }
  | { kind: 'compaction'; summary: string; tokensBefore: number; reason: ChatCompactionReason | null }
  | { kind: 'contextMoved'; blocks: number }
  | { kind: 'steps'; callId?: string | null; steps: ChatStepItem[] }
  | { kind: 'runEnd'; outcome: ChatRunOutcome; reason: string | null }

export type ChatStepStatus = 'pending' | 'inProgress' | 'done' | 'skipped' | 'failed'

export interface ChatStepItem {
  title: string
  status: ChatStepStatus
}

export type ChatMaintenance = 'compact' | 'shake' | 'backendSwitch'

export interface ChatToolRun {
  callId: string
  name: string
  arguments: unknown
  output: ChatContent[]
  details: unknown | null
}

type ChatQueueKind = 'steer' | 'followUp'

export interface ChatQueued {
  submissionId: string
  kind: ChatQueueKind
  parts: ChatPart[]
  from: ChatSender | null
}

export interface ChatAskOption {
  value: string
  label: string
  description: string | null
  recommended: boolean
}

export type ChatAskBlock =
  | { type: 'markdown'; text: string }
  | {
      type: 'choice'
      id: string
      question: string
      optional: boolean
      options: ChatAskOption[]
      multi: boolean
    }
  | {
      type: 'text'
      id: string
      question: string
      optional: boolean
      multiline: boolean
      placeholder: string | null
      prefill: string | null
    }
  | {
      type: 'number'
      id: string
      question: string
      optional: boolean
      integer: boolean
      min: number | null
      max: number | null
      default: number | null
    }

type ChatAnswerValue = string | number | string[]

export interface ChatAnswer {
  id: string
  value?: ChatAnswerValue
  other?: string
  note?: string
}

export interface ChatQuestions {
  callId: string
  blocks: ChatAskBlock[]
  deadlineMs: number | null
}

export interface ChatRetry {
  attempt: number
  maxRetries: number
  delayMs: number
  error: string | null
}

export interface ChatStats {
  contextTokens: number
  contextWindow: number
  contextTrigger: number | null
  contextReserve: number | null
  usage: ChatUsage
  tree: ChatUsage | null
}

export type ChatJobStatus = 'queued' | 'running' | 'helpersRunning' | 'finished' | 'failed' | 'interrupted'
export type ChatPromotion = 'async' | 'timer' | 'steer' | 'host'

interface ChatToolActivity {
  name: string
  target?: string | null
}

export interface ChatChildProgress {
  turns: number
  maxTurns: number
  tools: ChatToolActivity[]
  waiting?: boolean
}

interface ChatChildMeta {
  label: string
  agent: string | null
  team: ChatTeamRef | null
}

export type ChatJobKind =
  | {
      kind: 'command'
      command: string
      output: number
      promotion: ChatPromotion | null
      endedAt: number | null
      exit: ChatCommandExit | null
    }
  | {
      kind: 'script'
      label: string
      output: number
      promotion: ChatPromotion | null
      endedAt: number | null
      exit: ChatCommandExit | null
    }
  | {
      kind: 'child'
      sessionId: string
      agent: string | null
      model: string
      team: ChatTeamRef | null
      progress: ChatChildProgress | null
      unreadMail: number
    }

export interface ChatJob {
  id: string
  status: ChatJobStatus
  callId: string | null
  startedAt: number
  /** Finished results waiting to be delivered to the agent. */
  pendingResults: number
  kind: ChatJobKind
}

type ChatToolExposure = 'direct' | 'deferred'

export interface ChatSessionTool {
  name: string
  summary: string
  description: string
  parameters: Record<string, unknown>
  exposure: ChatToolExposure
  promoted: boolean
  allowedInMode: boolean
}

type ChatOutputStream = 'stdout' | 'stderr' | 'merged'

interface ChatOutputChunk {
  stream: ChatOutputStream
  text: string
}

export interface ChatJobOutput {
  chunks: ChatOutputChunk[]
  captureFailed: boolean
  truncated: boolean
  done: boolean
}

export interface ChatLiveSummary {
  running: boolean
  /** Number of answer fields, or null if no ask is pending. */
  pendingQuestions: number | null
  waitingAgentText: string | null
  pendingReviews: number
  pendingArtifactApprovals: number
  activeCommands: number
  activeChildren: number
}

type ChatNestedCellState = 'running' | 'done' | 'error'

export interface ChatNestedProgress {
  rootCallId: string
  total: number
  running: number
  failed: number
  toolCounts: [string, number][]
  cells: ChatNestedCellState[]
}

export interface ChatNestedToolCall {
  id: string
  callId: string
  name: string
  arguments: unknown
  text: string
  isError: boolean
  durationMs: number | null
  details: unknown | null
  timestamp: string
}

export type ChatBackend = { kind: 'native' } | { kind: 'driven' } | { kind: 'driver'; driver: string }

export interface ChatCapabilities {
  canCompact: boolean
  canShake: boolean
  canNavigate: boolean
  canForkLeaf: boolean
  canForkAtEntry: boolean
  canForkWhileRunning: boolean
  canSwitchModel: boolean
  canSwitchThinking: boolean
  canSwitchTier: boolean
  canSide: boolean
  canSteerMidTurn: boolean
}

/** One request setup: what was picked (`ChatLive.selected`) or what requests run with (`ChatLive.effective`). */
export interface ChatSetup {
  /** The persona; `null` = Default. */
  agent: string | null
  mode: string | null
  /** "provider/model" selector; `null` only for a read-only session with no recorded model. */
  model: string | null
  thinking: ChatThinking | null
  /** The chosen tier. */
  serviceTier: ChatServiceTier | null
  /** The tier `model` applies for that choice: the chosen one if supported, else standard. */
  appliedServiceTier: ChatServiceTier | null
}

/** The persona and mode an assistant reply ran under. */
interface ChatReplySetup {
  agent: string | null
  mode: string | null
}

export interface ChatLive {
  title: string | null
  /** Comma-separated icon name candidates, most specific first; the frontend resolves the first that exists. */
  icon: string | null
  running: boolean
  maintenance: ChatMaintenance | null
  /** What was last picked. */
  selected: ChatSetup
  /** What requests run with; differs from `selected` only until a run reaches its next request. */
  effective: ChatSetup
  tools: ChatToolRun[]
  nestedCalls: ChatNestedProgress[]
  queue: ChatQueued[]
  questions: ChatQuestions[]
  retry: ChatRetry | null
  autoPaused: boolean
  jobs: ChatJob[]
  stats: ChatStats
  /** Mode results awaiting review. */
  reviews: ChatReview[]
  /** Artifact publishes awaiting user approval. */
  artifactApprovals: ChatArtifactApproval[]
  /** Bumped when a file change is journaled in this session or a descendant. */
  filesRevision: number
  /** The driver's own model list; empty unless the session runs on a driver. */
  availableModels: ChatModel[]
  /** Thinking levels for the selected model. */
  availableThinking: ChatThinking[]
}

/** A mode result awaiting review, mirroring `axo::PendingResult`. */
export interface ChatReview {
  callId: string
  mode: string
  result: unknown
  /** The mode is marked `axome: { plan: true }`. */
  plan: boolean
}

type ChatCommandPolicy = 'alongside' | 'when_idle' | 'queued'

type ChatCommandKind =
  | { kind: 'builtin'; /** Inlined JSON Schema object. */ parameters: Record<string, unknown> }
  | { kind: 'skill'; argumentHint: string | null }
  | { kind: 'mode'; argumentHint: string | null }
  | { kind: 'registered'; argumentHint: string | null }

/** One catalog entry, mirroring `axo::CommandInfo`. */
export type ChatCommand = {
  name: string
  description: string
  policy: ChatCommandPolicy
  origin: string | null
  hidden?: boolean
} & ChatCommandKind

export interface ChatSkillInfo {
  name: string
  description: string
  path: string
  modelInvocable: boolean
  argumentHint: string | null
}

type ChatAgentRunAs = 'root' | 'subagent' | 'any'

export interface ChatAgentInfo {
  name: string
  description: string
  team: boolean
  runAs: ChatAgentRunAs | null
  model: string | null
  tools: string[] | null
  bashReadOnly: boolean
  maxTurns: number | null
  structuredOutput: boolean
  members: string[]
  path: string | null
}

interface ChatModeInfo {
  name: string
  description: string
  argumentHint: string | null
  modelInvocable: boolean
  model: string | null
  toolsAllow: string[] | null
  toolsDeny: string[]
  bashReadOnly: boolean
  /** Where `write` and `edit` may write; `null` = unrestricted. */
  writes: string[] | null
  resultReviewed: boolean | null
  path: string | null
  /** The mode is marked `axome: { plan: true }`. */
  plan: boolean
}

/** Why a compaction checkpoint was written. */
export type ChatCompactionReason = 'manual' | 'threshold' | 'overflow' | 'backendSwitch' | 'fork'

/** What follows accepting a reviewed plan. */
export type ChatPlanThen = 'save' | 'work' | 'compactWork'

interface ChatKeywordInfo {
  name: string
  description: string
  requiresTools: string[]
  model: string | null
  path: string | null
}

export interface ChatToolbox {
  skills: ChatSkillInfo[]
  agents: ChatAgentInfo[]
  modes: ChatModeInfo[]
  keywords: ChatKeywordInfo[]
  diagnostics: string[]
}

interface ChatPromptSection {
  name: string
  body: string
}

export interface ChatContextFile {
  path: string
  content: string
  nested: boolean
}

export interface ChatContextDetails {
  prompt: ChatPromptSection[]
  contextFiles: ChatContextFile[]
}

/** The session's `local://` files and the canonical directory they live in. */
export interface ChatLocalFiles {
  /** Canonical absolute path of the `local://` root, for matching ledger paths under it. */
  root: string
  files: ChatLocalFile[]
}

/** A file under the session's `local://` root. */
interface ChatLocalFile {
  /** Relative to the `local://` root, `/`-separated. */
  path: string
  size: number
}

/** A keyword occurrence in a composer text; offsets are UTF-16 code units, end exclusive. */
export interface ChatKeywordMatch {
  name: string
  start: number
  end: number
}

/** Why a chat that is not Done opened read-only. */
export type ChatBlocked = { kind: 'folderMissing'; path: string } | { kind: 'openFailed'; message: string }

export interface ChatState {
  sessionId: string
  readOnly: boolean
  blocked: ChatBlocked | null
  isChild: boolean
  rootSessionId?: string | null
  childMeta?: ChatChildMeta | null
  entries: ChatEntry[]
  streaming: ChatBlock[] | null
  live: ChatLive
  commands: ChatCommand[]
  toolOrigins: Record<string, string>
  extensionDiagnostics: string[]
  sessionTools: ChatSessionTool[]
  toolbox: ChatToolbox
  backend: ChatBackend
  capabilities: ChatCapabilities
}

type ChatDelta =
  | { type: 'start' }
  | { type: 'text'; index: number; text: string }
  | { type: 'thinking'; index: number; text: string }
  | { type: 'toolCall'; index: number; id: string; name: string; arguments: unknown | null; partial: boolean }
  | { type: 'toolOutput'; callId: string; content: ChatContent[]; details: unknown | null }
  | { type: 'nestedProgress'; progress: ChatNestedProgress }

export type ChatEvent =
  | { type: 'snapshot'; state: ChatState }
  | { type: 'entry'; entry: ChatEntry }
  | { type: 'live'; live: ChatLive }
  | { type: 'sessionTools'; tools: ChatSessionTool[] }
  | {
      type: 'extensionCatalog'
      commands: ChatCommand[]
      toolOrigins: Record<string, string>
      diagnostics: string[]
      toolbox: ChatToolbox
    }
  | { type: 'delta'; delta: ChatDelta }
  | { type: 'jobOutput'; jobId: string; reset: boolean; output: ChatJobOutput }
  | { type: 'error'; message: string }
  | { type: 'closed'; message: string; missing: boolean }
  /** The chat switched backends in place; update backend and capabilities. */
  | { type: 'backendChanged'; backend: ChatBackend; capabilities: ChatCapabilities }
  /** A requested selection was not applied; `reason` is a finished sentence. */
  | { type: 'selectionKept'; requested: string; reason: string }
  | { type: 'reconnecting' }

/** How a fork carried conversation history into the new session. */
export type ChatForkOutcome = 'native' | 'seededExcerpt' | 'seededSummarized'

export interface ChatForkInfo {
  sessionId: string
  editable: ChatPart[] | null
  outcome: ChatForkOutcome
}

export type ChatLinkTarget =
  | { kind: 'file'; path: string; isDir: boolean; readOnly?: boolean }
  | { kind: 'virtual'; text: string }
  | { kind: 'unhandled' }

/** A snapshot blob and the session whose store holds it. */
export interface ChatBlob {
  sessionId: string
  sha: string
}

/** One file's net change over a set of recorded mutations in a session tree. */
export interface ChatFileChange {
  /** Absolute host path. */
  path: string
  key: string
  url: string | null
  status: 'added' | 'modified' | 'deleted'
  /** Absent when the file was created, or its earlier bytes were not captured. */
  before: ChatBlob | null
  /** Absent when the file was deleted. */
  after: ChatBlob | null
  binary: boolean
  omitted: boolean
  discontinuous: boolean
  additions: number | null
  deletions: number | null
  /** A command, not a file tool, made at least one of the mutations. */
  observed: boolean
  /** At least one mutation came from a call that was cut short. */
  unfinished: boolean
}

/** Root-session entry ids whose changes are netted together. */
export interface ChatChangeGroup {
  id: string
  entries: string[]
}

export interface ChatChanges {
  /** Net change per file over the whole session tree. */
  session: ChatFileChange[]
  /** Net change per file for each requested group that has any, by group id. */
  groups: Record<string, ChatFileChange[]>
}

// Agent Board

export type ChatBoardScope =
  { kind: 'board' } | { kind: 'team'; ownerSessionId: string; teamId: string; name?: string | null }

type ChatBoardSender = { kind: 'user' } | { kind: 'agent'; sessionId: string; label: string }

export type ChatBoardMessageKind = 'broadcast' | 'task' | 'message' | 'steer' | 'followUp' | 'note' | 'result'

export type ChatBoardRecipientStatus = 'queued' | 'delivered' | 'skipped'

interface ChatBoardDelivery {
  sessionId: string
  label: string
  status: ChatBoardRecipientStatus
}

export interface ChatBoardTeamSummary {
  ownerSessionId: string
  teamId: string
  name?: string | null
  member: string
}

export interface ChatBoardParticipant {
  sessionId: string
  parentSessionId?: string | null
  jobId?: string | null
  label: string
  agent?: string | null
  team?: ChatBoardTeamSummary | null
}

export interface ChatBoardMessage {
  seq: number
  id: string
  atMs: number
  scope: ChatBoardScope
  from: ChatBoardSender
  kind: ChatBoardMessageKind
  wake: string[]
  text: string
  recipients: ChatBoardDelivery[]
}

interface ChatBoardSnapshot {
  rootSessionId: string
  readOnly: boolean
  participants: ChatBoardParticipant[]
  messages: ChatBoardMessage[]
  hasMore: boolean
}

export interface ChatBoardPage {
  messages: ChatBoardMessage[]
  hasMore: boolean
}

export type ChatBoardEvent =
  | { type: 'snapshot'; snapshot: ChatBoardSnapshot }
  | { type: 'participant'; participant: ChatBoardParticipant }
  | { type: 'message'; message: ChatBoardMessage }
  | { type: 'receipt'; messageId: string; sessionId: string; status: ChatBoardRecipientStatus }
  | { type: 'closed'; message: string; missing: boolean }
  | { type: 'reconnecting' }

export interface PinnedUsageLimit {
  providerId: string
  limitId: string
}

export type ThemeMode = 'system' | 'light' | 'dark'

export interface ThemePalette {
  background: string
  foreground: string
  accent: string
}

export interface ThemeFile {
  light: ThemePalette
  dark: ThemePalette
}

export interface ThemeFilePayload {
  path: string
  loaded: boolean
  readOnly: boolean
  theme: ThemeFile
}

export interface BackgroundEntry {
  id: string
  name: string
  version: string
}

export interface BackgroundContent {
  id: string
  html: string
}

export interface WindowSettings {
  theme: ThemeMode
  background?: string
  backgroundOpacity?: number
  showSubscriptionsApplet?: boolean
  subscriptionsWarnAt?: number | null
  subscriptionsPinnedLimits?: Record<string, PinnedUsageLimit>
}

export interface TypographySettings {
  uiFontFamily: string
  codeFontFamily: string
  codeFontSize: number
  terminalFontFamily: string | null
  terminalFontSize: number | null
}

export interface NixSettings {
  evalTimeoutSecs: number
}

interface ExplorerSettings {
  exclude: Record<string, boolean>
  excludeGitignore: boolean
  compactFolders: boolean
}

/** One row of a directory listing. A compacted chain's `name` carries the run. */
export interface ExplorerDirEntry {
  name: string
  path: string
  is_dir: boolean
  ignored: boolean
  excluded: boolean
  /** Directories a compacted chain swallowed, excluding `path` itself. */
  hops: string[]
}

export interface ExplorerPathList {
  paths: string[]
  truncated: boolean
}

/** A file's text plus the version of the bytes it was read from. */
export interface FileContent {
  content: string
  version: string
}

/** Project-relative directories whose contents changed; '' is the root. */
export interface FilesChangedEvent {
  folder_path: string
  dirs: string[]
}

/** Git freshness notification for one open folder. */
export interface GitChangedEvent {
  folder_path: string
  scope: 'summary' | 'all'
  /** Watcher failure; null for a normal filesystem change. */
  error: string | null
}

interface FormattingLanguageSettings {
  formatter: string
}

export type FormattingSettings = Record<string, FormattingLanguageSettings>

interface ShellPresetSettings {
  command?: string | null
  args: string[]
  env: Record<string, string>
  startup?: string | null
}

interface ShellSettings {
  binaryPathOverride?: string | null
  extraArgs: string[]
  defaultPreset?: string | null
  presets: Record<string, ShellPresetSettings>
}

export interface ShellConfig {
  binaryPathOverride: string | null
  extraArgs: string[]
}

interface ShellPresetEntry {
  name: string
  shell: string
}

export interface ShellListing {
  shell: string
  presets: ShellPresetEntry[]
  default_preset: string | null
}

type MachineSource = 'direct' | 'coordinator'
export interface Machine {
  id: string
  name: string
  addresses: string[]
  source: MachineSource
}

/** The wire sends `connected` and `unreachable`; `idle` is the client's own "no status yet". */
export type MachineState = 'idle' | 'connected' | 'unreachable'
type MachineRoute = 'direct' | 'relay'
export interface MachineStatus {
  state: MachineState
  lastError: string | null
  route: MachineRoute | null
}

export interface MachineStatusEvent {
  host: string
  status: MachineStatus
}

export interface Membership {
  coordinatorId: string
  coordinatorName: string
  syncedAt: string
  declared: boolean
}

export interface Member {
  id: string
  name: string
  addresses: string[] | null
  joinedAt: string
  lastSeen: string | null
  declared: boolean
}

export interface PairedDevice {
  id: string
  name: string
  declared: boolean
}

export interface FileStat {
  size: number
  version: string
  regular: boolean
}

export interface FileReadProgress {
  requestId: string
  folderPath: string
  filePath: string
  bytes: number
  total: number
}

interface EffectiveLspServerSettings {
  enabled: boolean
  binaryPathOverride: string | null
  extraArgs: string[]
  trace: LspTraceLevel
  settings: unknown | null
}

interface GitSettings {
  worktreeCopy: Record<string, boolean>
}

type AxoQueueMode = 'all' | 'one-at-a-time'
type AxoDevShellMode = 'off' | 'direnv' | 'nix'
export type AxoProjectAccess = 'ignore' | 'read' | 'trust'
type AxoSummaryRequest = 'live' | 'separate'
type AxoContextFiles = boolean | Record<string, boolean> | 'nested'
type AxoCacheTtl = '5m' | '1h'
type AxoCacheWarming = 'off' | 'streaming' | 'idle'

interface AxoCacheTtlSettings {
  root: AxoCacheTtl | null
  child: AxoCacheTtl
}

interface AxoReadSettings {
  outlineMinBytes: number
}

interface AxoCodemodeSettings {
  enabled: boolean
  promoteAfterMs: number
  cpuMs: number
  memoryMb: number
  maxCalls: number
  maxInFlight: number
  maxOutputTokens: number
}

interface AxoBashSettings {
  devShell: AxoDevShellMode
  devShellRef: string
  devShellWatch: string[]
  devShellTimeoutMs: number
  ci: boolean
  promoteAfterMs: number
  blockToolViews: boolean
}

interface AxoAskSettings {
  timeoutMs: number | null
}

interface AxoProjectFiles {
  skills: boolean
  config: boolean
}

interface AxoProjectSettings {
  files: AxoProjectFiles
  access: AxoProjectAccess
  paths: Record<string, AxoProjectAccess>
}

interface AxoCompactionSettings {
  enabled: boolean
  maxContext: number | null
  reserveTokens: number | null
  keepRecentTokens: number | null
  summaryRequest: AxoSummaryRequest
}

interface AxoRetrySettings {
  maxRetries: number
  baseDelayMs: number
  maxDelayMs: number
}

type AxoTierOnModelChange = 'reset' | 'keep'
type AxoSubagentTier = 'standard' | 'inherit'

interface AxoServiceTierSettings {
  onModelChange: AxoTierOnModelChange
}

interface AxoSubagentSettings {
  maxDepth: number
  maxConcurrent: number
  maxTurns: number
  defaultModel: string | null
  models: Record<string, string>
  serviceTier: AxoSubagentTier
  contextFiles: AxoContextFiles
}

interface AxoKeywordSettings {
  enabled: boolean
  disabled: string[]
}

interface AxoWebSearchSettings {
  enabled: boolean
  providers: string[]
  searxngUrl: string | null
  groundedModel: string | null
}

interface AxoDocsSettings {
  enabled: boolean
  ttlHours: number
  retentionDays: number
  sources: string[]
}

interface AxoBrowserSettings {
  enabled: boolean
  headless: boolean
  cdpUrl: string | null
  executablePath: string | null
  idleCloseSecs: number
}

/** Dense rule lists for editors; reads arrive as `AxoModelRuleListWire`. */
export interface AxoModelRuleList {
  allow: string[]
  block: string[]
}

/** Dense global and per-provider rules for editors; reads arrive as `AxoModelPolicyRulesWire`. */
export interface AxoModelPolicyRules {
  allow: string[]
  block: string[]
  providers: Record<string, AxoModelRuleList>
}

/** Serialized rule lists: the host omits empty lists. */
export interface AxoModelRuleListWire {
  allow?: string[]
  block?: string[]
}

/** Serialized rules: the host omits empty lists and an empty provider map. */
export interface AxoModelPolicyRulesWire {
  allow?: string[]
  block?: string[]
  providers?: Record<string, AxoModelRuleListWire>
}

/** Unticked entries (`block`, exact `provider` or `provider/model`) plus global and per-provider regex `rules`. */
interface AxoModelPolicy {
  block: string[]
  rules?: AxoModelPolicyRulesWire
}

export interface AxoSettings {
  /** Default folder for new chats on this machine; null selects ~/Axome. */
  homeFolder: string | null
  extensions: AxoEnabledExtension[]
  projectExtensions: Record<string, AxoEnabledExtension[]>
  defaultModel: string | null
  defaultAgent: string | null
  /** Where accepted plans are saved, relative to the folder or absolute. */
  plansDir: string
  /** Title and icon new chats from their first reply. */
  generateTitles: boolean
  /** The pi bridge; global settings only. */
  pi: { enabled: boolean; credentials: AxoPiCredentials }
  /** The Antigravity (`agy acp`) bridge; global settings only. */
  agy: AxoAgySettings
  /** Which models Axome admits; global settings only. */
  modelPolicy: AxoModelPolicy
  modelRoles: Record<string, string>
  serviceTier: AxoServiceTierSettings
  cacheTtl: AxoCacheTtlSettings
  cacheWarming: AxoCacheWarming
  homeAgentsDir: boolean
  steeringMode: AxoQueueMode
  followUpMode: AxoQueueMode
  contextFiles: Record<string, boolean>
  nestedContextFiles: boolean
  extendedContext: boolean
  bash: AxoBashSettings
  ask: AxoAskSettings
  read: AxoReadSettings
  codemode: AxoCodemodeSettings
  project: AxoProjectSettings
  compaction: AxoCompactionSettings
  retry: AxoRetrySettings
  subagents: AxoSubagentSettings
  keywords: AxoKeywordSettings
  webSearch: AxoWebSearchSettings
  docs: AxoDocsSettings
  browser: AxoBrowserSettings
}

interface MemoryBank {
  path: string | null
}

interface MemoryCapture {
  compaction: boolean
  close: boolean
  notify: boolean
}

export interface MemorySettings {
  enabled: boolean
  semantic: boolean
  bank: string
  exclude: boolean
  banks: Record<string, MemoryBank>
  capture: MemoryCapture
}

export interface MemoryStatus {
  enabled: boolean
  embed: {
    state: 'disabled' | 'missing' | 'downloading' | 'ready' | 'failed'
    received: number
    total: number
    error: string | null
  }
  banks: { name: string; path: string; exists: boolean; notes: number; default: boolean }[]
}

/** Ghost-text suggestions while typing a prompt; global settings only. */
export interface PredictSettings {
  enabled: boolean
  /** Adds the small language model (145 MB download). */
  model: boolean
  /** Words suggested beyond the current one, 0-2. Needs `model`. */
  nextWords: number
  /** Minimum confidence (0.05-0.95) for next-word suggestions. Lower shows more often. */
  nextWordThreshold: number
}

/** Text to show after the caret. */
export interface PredictSuggestion {
  text: string
  confidence: number
}

type PredictModelState =
  | { state: 'off' }
  | { state: 'missing' }
  | { state: 'downloading'; received: number; total: number }
  | { state: 'ready' }
  | { state: 'failed'; error: string }

export interface PredictStatus {
  enabled: boolean
  model: PredictModelState
}

type MemoryCaptureTrigger = 'compaction' | 'close'
type MemoryFactOutcome = 'new' | 'updated' | 'known'

export interface MemoryCaptureQuery {
  sessionId: string | null
  bank: string | null
  limit: number
}

export interface MemoryCapturedFact {
  id: number
  outcome: MemoryFactOutcome
  category: string
  text: string
  /** The observation an `updated` fact replaced. */
  previous: string | null
  /** Bank-relative note path without `.md`. */
  note: string
  /** Absolute note file on the host. */
  path: string
  reverted: boolean
}

export interface MemoryCaptureRun {
  id: number
  sessionId: string
  /** Host-local folder path. */
  folderPath: string
  title: string | null
  bank: string
  trigger: MemoryCaptureTrigger
  anchorEntryId: string | null
  startedAt: string
  /** `null` while the capture runs. */
  endedAt: string | null
  error: string | null
  noModel: boolean
  facts: MemoryCapturedFact[]
}

interface EffectiveSettings {
  axo: AxoSettings
  memory: MemorySettings
  predict: PredictSettings
  sharing: ShareSettings
  window: WindowSettings
  typography: TypographySettings
  nix: NixSettings
  explorer: ExplorerSettings
  git: GitSettings
  formatting: FormattingSettings
  shell: ShellSettings
  lsp: { servers: Record<string, EffectiveLspServerSettings> }
  machines: Record<string, { id: string; addresses: string[] }>
}

type SettingsLayerKind = 'global' | 'folder'
type SettingsDiagnosticCode = 'parse_error' | 'invalid_value' | 'unknown_key'
type SettingsDiagnosticSeverity = 'warning' | 'error'
export interface SettingsDiagnostic {
  layer: SettingsLayerKind
  path: string
  pointer: string
  code: SettingsDiagnosticCode
  severity: SettingsDiagnosticSeverity
  message: string
}

export interface EffectiveSettingsPayload {
  settings: EffectiveSettings
  diagnostics: SettingsDiagnostic[]
}

export interface SettingsFileResult {
  path: string
}

export interface ShortcutsFilePayload {
  path: string
  loaded: boolean
  value: unknown
}

export interface SettingsChangedEvent {
  layer: SettingsLayerKind
  folder_path?: string | null
  generation: number
  diagnostics: SettingsDiagnostic[]
}

export interface SettingsPayload {
  axo: AxoSettings
  memory: MemorySettings
  predict: PredictSettings
  sharing: ShareSettings
  window: WindowSettings
  typography: TypographySettings
  nix: NixSettings
  formatting: FormattingSettings
  lsp: EffectiveSettings['lsp']
  shell: ShellSettings
}

type LspTraceLevel = 'off' | 'messages' | 'verbose'
type LspServerConnectionStatus = 'connected' | 'missing' | 'error' | 'disabled'
type LspTransportTraceDirection = 'incoming' | 'outgoing' | 'stderr'
type SettingsPageKind = 'language' | 'nix'

interface LanguageContribution {
  id: string
  label: string
  aliases: string[]
  extensions: string[]
  filenames: string[]
}

export interface LspDocumentSelector {
  language: string | null
  extensions: string[]
  filenames: string[]
}

// Optional per-server settings descriptor sourced from the integration
// manifest. `schema` is an inlined JSON Schema object usable by Monaco
// for autocomplete/validation; `section` hints which LSP workspace
// configuration section the JSON is expected to slot into; `defaults`
// seeds the JSON editor when the user has no settings yet.
interface LspServerSettingsDescriptor {
  section: string | null
  defaults: unknown
  schema: unknown
}

export interface LanguageFormatterPolicy {
  language_id: string
  language_label: string
  options: FormatterOption[]
  default: string
}

interface FormatterOption {
  id: string
  label: string
}

export interface SettingsPage {
  id: string
  kind: SettingsPageKind
  label: string
  icon_filename: string
  language_ids: string[]
  server_definition_ids: string[]
}

interface IntegrationRuntimeCatalog {
  languages: LanguageContribution[]
  formatter_policies: LanguageFormatterPolicy[]
}

interface IntegrationSettingsCatalog {
  pages: SettingsPage[]
}

interface IntegrationDiagnostic {
  integration_id: string | null
  path: string
  message: string
}

export interface IntegrationCatalog {
  runtime: IntegrationRuntimeCatalog
  settings: IntegrationSettingsCatalog
  diagnostics: IntegrationDiagnostic[]
}

export interface IntegrationGrammar {
  integration_id: string
  language: string
  embedded_languages: string[]
  grammar: Record<string, unknown>
}

type FormatterAvailability = 'available' | 'missing'

export interface FormatterStatus {
  formatter_id: string
  label: string
  integration_id: string
  integration_label: string
  languages: string[]
  status: FormatterAvailability
  resolved_path: string | null
  message: string | null
  install_hint: string
}

export interface LspServerConfig {
  serverDefinitionId: string
  enabled: boolean
  binaryPathOverride: string | null
  extraArgs: string[]
  trace: LspTraceLevel
  settings: unknown | null
}

interface LspServerStatus {
  server_definition_id: string
  integration_id: string
  integration_label: string
  label: string
  enabled: boolean
  status: LspServerConnectionStatus
  resolved_path: string | null
  message: string | null
  install_hint: string
  document_selectors: LspDocumentSelector[]
  initialization_options: unknown
  settings: LspServerSettingsDescriptor | null
}

export interface LspServerSettingsEntry {
  server: LspServerStatus
  config: LspServerConfig
}

export type LspEvent =
  | {
      type: 'started'
      session_id: string
      pid: number | null
      resolved_path: string | null
    }
  | {
      type: 'message'
      session_id: string
      payload_json: string
    }
  | {
      type: 'trace'
      session_id: string
      direction: LspTransportTraceDirection
      payload: string
    }
  | {
      type: 'exit'
      session_id: string
      code: number | null
    }
  | {
      type: 'error'
      session_id: string
      message: string
    }

export interface GitChange {
  path: string
  status: string
  staged: boolean
  additions: number | null
  deletions: number | null
  /** Original path of a staged rename or copy. */
  old_path: string | null
}

/** One `git status`, for a folder that is not claimed. Field names are the wire's. */
export interface GitBrief {
  is_repo: boolean
  branch: string | null
  changed: number
  additions: number
  deletions: number
  ahead: number | null
  behind: number | null
}

export interface GitSummary {
  is_repo: boolean
  branch: string | null
  base_ref: string | null
  ahead: number | null
  behind: number | null
  changes: GitChange[]
  staged_count: number
  unstaged_count: number
  untracked_count: number
  upstream: string | null
  detached: boolean
  unborn: boolean
  /** HEAD commit hash; null when unborn. */
  head: string | null
  operation: GitOperation | null
  conflicts: GitConflict[]
  message_template: string | null
}

export type GitOperationKind = 'merge' | 'rebase' | 'cherry_pick' | 'revert'

export interface GitOperation {
  kind: GitOperationKind
  target: string | null
  headName: string | null
  step: number | null
  total: number | null
  commit: BranchCommitRef | null
}

export type GitConflictKind =
  | 'both_modified'
  | 'both_added'
  | 'both_deleted'
  | 'added_by_us'
  | 'added_by_them'
  | 'deleted_by_us'
  | 'deleted_by_them'

export interface GitConflict {
  path: string
  kind: GitConflictKind
}

export type GitPathsOp =
  | { kind: 'stage'; files: string[] | null; allowConflictMarkers: boolean }
  | { kind: 'unstage'; files: string[] | null }
  | { kind: 'discard'; files: string[] | null; permanent: boolean }
  | { kind: 'ignore'; files: string[] }

export interface GitCommitOptions {
  amend: boolean
  all: boolean
  signOff: boolean
  noVerify: boolean
}

export interface GitRemote {
  name: string
  fetchUrl: string | null
  pushUrl: string | null
  pushDefault: boolean
}

export interface GitTag {
  name: string
  hash: string
  shortHash: string
  annotated: boolean
  subject: string
  date: string
}

export type GitTagOp =
  | { kind: 'create'; name: string; rev: string; message: string | null }
  | { kind: 'delete'; name: string }
  | { kind: 'push'; remote: string; name: string | null }
  | { kind: 'delete_remote'; remote: string; name: string }

export type GitRemoteConfigOp =
  | { kind: 'add'; name: string; url: string }
  | { kind: 'remove'; name: string }
  | { kind: 'rename'; oldName: string; newName: string }
  | { kind: 'set_url'; name: string; url: string }

export type GitResetMode = 'soft' | 'mixed' | 'hard'

export type GitHistoryOp =
  | { kind: 'cherry_pick'; rev: string }
  | { kind: 'revert'; rev: string }
  | { kind: 'reset'; rev: string; mode: GitResetMode }

export type GitRemoteOp =
  | { kind: 'fetch'; remote: string | null }
  | { kind: 'pull'; rebase: boolean }
  | { kind: 'push'; branch: string | null; force: boolean }
  | { kind: 'publish'; branch: string | null; remote: string | null }
  | { kind: 'sync'; rebase: boolean }

export type GitStashScope =
  { kind: 'all'; includeUntracked: boolean } | { kind: 'staged' } | { kind: 'paths'; paths: string[] }

export type GitStashOp =
  | { kind: 'push'; message: string | null; scope: GitStashScope }
  | { kind: 'apply'; index: number }
  | { kind: 'pop'; index: number }
  | { kind: 'drop'; index: number }
  | { kind: 'clear' }
  | { kind: 'branch'; index: number; name: string }

export interface GitWorktree {
  path: string
  head: string | null
  branch: string | null
  isMain: boolean
  isCurrent: boolean
  bare: boolean
  locked: string | null
  prunable: string | null
}

export interface GitWorktreeList {
  commonDir: string
  mainPath: string | null
  worktrees: GitWorktree[]
}

export type GitWorktreeCheckout =
  | { kind: 'existing_branch'; name: string }
  | { kind: 'new_branch'; name: string; base: string }
  | { kind: 'detached'; rev: string }

export type GitWorktreeOp =
  | { kind: 'add'; destination: string; checkout: GitWorktreeCheckout }
  | { kind: 'remove'; worktreePath: string; force: boolean }
  | { kind: 'prune' }
  | { kind: 'migrate'; worktreePath: string }

export type GitWorktreeResult =
  | { kind: 'added'; path: string; copyComplete: boolean; warnings: string[] }
  | { kind: 'removed' }
  | { kind: 'pruned' }
  | { kind: 'migrated'; mainPath: string; recoveryStash: string | null }

export type GitBranchOp =
  | { kind: 'checkout'; name: string }
  | { kind: 'checkout_detached'; rev: string }
  | { kind: 'checkout_remote'; remoteName: string; localName: string }
  | { kind: 'create'; name: string; base: string; checkout: boolean }
  | { kind: 'rename'; oldName: string; newName: string }
  | { kind: 'delete'; name: string; force: boolean }
  | { kind: 'delete_remote'; remote: string; name: string }
  | { kind: 'set_upstream'; branch: string; upstream: string }
  | { kind: 'unset_upstream'; branch: string }
  | { kind: 'fast_forward'; name: string }
  | { kind: 'merge'; source: string; noFf: boolean }
  | { kind: 'rebase'; target: string }

export type GitSequencerAction = { kind: 'continue'; message: string | null } | { kind: 'skip' } | { kind: 'abort' }

export type GitConflictSide = 'ours' | 'theirs'

export type GitConflictsOp =
  { kind: 'take_side'; files: string[]; side: GitConflictSide } | { kind: 'delete'; files: string[] }

type GitRefKind = 'branch' | 'remote_branch' | 'tag'

export interface GitRef {
  kind: GitRefKind
  name: string
  current: boolean
}

export interface GraphCommit {
  hash: string
  short_hash: string
  parents: string[]
  author: string
  date: string
  message: string
  refs: GitRef[]
}

export interface CommitDetail {
  hash: string
  short_hash: string
  parents: string[]
  author: string
  date: string
  message: string
  body: string
  files: FileDiff[]
}

export interface GitQuickDiffData {
  indexContent: string | null
  headContent: string | null
  hasIndexChanges: boolean
}

// DIFF METADATA //
//
// Mirrors `src-crates/axome-protocol/src/file_diff.rs`: metadata for
// one changed file; contents via `DiffFileContent`.

export type GitStatusKind =
  'added' | 'modified' | 'deleted' | 'renamed' | 'copied' | 'untracked' | 'unmerged' | 'unknown'

export type DiffSource =
  | { kind: 'working'; staged: boolean }
  | { kind: 'commit'; hash: string }
  | { kind: 'stash'; index: number }
  | { kind: 'range'; base: string; target: string | null }

export interface FileDiff {
  path: string
  oldPath: string | null
  status: GitStatusKind
  additions: number | null
  deletions: number | null
}

type DiffPatchOmitted = 'binary' | 'too_large'

/** One file's `diff --git` section; header lines only when `omitted` is set. */
export interface DiffFilePatch {
  patch: string
  omitted: DiffPatchOmitted | null
}

// Per-file content payload for working-tree, commit and stash diffs.
// Mirrors `DiffFileContent` in `src-crates/axome-protocol/src/git.rs`.
export interface DiffFileContent {
  oldContent: string | null
  newContent: string | null
  binary: boolean
}

export interface FilePasteMapping {
  source: string
  destination: string
}

export interface FilePasteCollision {
  source: string
  destination: string
}

// JSON Schema for a project-scoped config file (e.g. .axome/tasks.jsonc).
// Schemas are derived from Rust types via schemars so they can't drift
// from the deserialization contract.
export interface ConfigSchemaEntry {
  id: string
  fileMatch: string[]
  schema: unknown
}

// Mirror of Rust `TaskDefinition` (src-crates/axome-protocol/src/task.rs).
// camelCase here matches the `#[serde(rename_all = "camelCase")]` on
// the source type.
export interface TaskDefinition {
  id: string
  label: string
  command: string
  shell?: string
  cwd?: string
  env?: Record<string, string>
  icon?: string
  group?: string
  singleton?: boolean
  confirm?: boolean
  runOn?: 'worktreeCreated'
}

export type NoteColor = 'red' | 'orange' | 'yellow' | 'green' | 'teal' | 'blue' | 'purple'

interface NoteComment {
  id: number
  text: string
  /** This comment closed the note. */
  closed: boolean
  sessionId: string | null
  createdAt: string
}

export interface Note {
  id: string
  /** Derived from the body by the backend. */
  title: string
  parts: ChatPart[]
  tags: string[]
  color: NoteColor | null
  pinned: boolean
  archived: boolean
  /** Archived by axo's closing comment rather than by the user. */
  closedByAxo: boolean
  /** Oldest first. */
  comments: NoteComment[]
  createdAt: string
  updatedAt: string
}

/** What the user edits. `id: null` creates the note. */
export interface NoteInput {
  id: string | null
  parts: ChatPart[]
  tags: string[]
  color: NoteColor | null
  pinned: boolean
}

/** A committed save; `cleanupWarning` reports stray attachment files left behind. */
export interface NoteSaved {
  note: Note
  cleanupWarning: string | null
}

/** A committed delete; see `NoteSaved.cleanupWarning`. */
export interface NoteDeleted {
  cleanupWarning: string | null
}

export interface StashEntry {
  index: number
  message: string
  date: string
}

// BRANCHES //
//
// Mirror of `src-crates/axome-protocol/src/branch.rs`. The Rust types use
// `#[serde(rename_all = "camelCase")]` so JSON keys match the TS
// shape directly.

type BranchKind = 'local' | 'remote'

interface BranchCommitRef {
  hash: string
  shortHash: string
  subject: string
  author: string
  /** ISO-8601 author date. */
  date: string
}

export interface BranchSummary {
  name: string
  kind: BranchKind
  /** True for the currently checked-out HEAD (one local row at most). */
  isCurrent: boolean
  upstream: string | null
  worktreePath: string | null
  ahead: number
  behind: number
  tip: BranchCommitRef
}

// NIX ENVIRONMENT //

type NixEnvStatus = 'pending' | 'evaluating' | 'ready' | 'error' | 'timeout'

export interface NixDiagnostic {
  message: string
  line: number
  column: number
}

export interface NixEnvRecord {
  folder_path: string
  nix_file: string
  status: NixEnvStatus
  error_message: string | null
  evaluated_at: string | null
  created_at: string
  updated_at: string
}

export interface NixDetection {
  folder_path: string
  detected_files: string[]
  selected: NixEnvRecord | null
}

export interface AxoEnabledExtension {
  id: string
  group: string | null
}

export interface AxoExtensions {
  bun: AxoBun
  host: AxoExtension[]
  project: AxoProjectExtensions | null
  collisions: AxoProviderCollision[]
  diagnostics: AxoExtensionDiagnostic[]
}

interface AxoBun {
  path: string | null
  searched: string[]
}

interface AxoProjectExtensions {
  folder: string
  access: AxoProjectAccess
  rootExists: boolean
  items: AxoExtension[]
  collisions: AxoProviderCollision[]
  diagnostics: AxoExtensionDiagnostic[]
}

type AxoExtensionOrigin = 'installed' | 'userFolder' | 'projectFolder' | 'missing'

export type AxoExtensionPhase = 'cold' | 'installing' | 'starting' | 'ready' | 'restarting' | 'disabled' | 'unavailable'

export interface AxoExtensionProblem {
  kind: AxoExtensionProblemKind
  message: string
}

type AxoExtensionProblemKind =
  'bun' | 'notFound' | 'invalid' | 'dependenciesMissing' | 'dependencyInstall' | 'load' | 'crash' | 'setup'

export interface AxoExtension {
  id: string
  origin: AxoExtensionOrigin
  enabled: boolean
  position: number | null
  group: string | null
  phase: AxoExtensionPhase | null
  problem: AxoExtensionProblem | null
  adds: AxoExtensionAdds
  install: AxoExtensionInstall | null
  dataDir: string
  failure: AxoExtensionFailure | null
}

export interface AxoExtensionAdds {
  providers: AxoExtensionProvider[]
  tools: string[]
  commands: string[]
  toolPolicy: string[]
  spawnHook: boolean
}

interface AxoExtensionProvider {
  id: string
  models: number
  login: boolean
}

interface AxoExtensionInstall {
  origin: string
  revision: string | null
  gitRef: string | null
  url: string | null
  installedAt: number | null
  previous: AxoExtensionCopy | null
}

interface AxoExtensionCopy {
  revision: string | null
  installedAt: number | null
}

export interface AxoExtensionFailure {
  title: string
  output: string | null
}

export interface AxoProviderCollision {
  provider: string
  winner: string
  hidden: AxoHiddenProvider
}

type AxoHiddenProvider =
  { type: 'extension'; id: string } | { type: 'loaded' } | { type: 'registered' } | { type: 'layer' }

export interface AxoExtensionDiagnostic {
  id: string
  message: string
}

export interface AxoRunnerMemory {
  members: string[]
  group: string | null
  pssBytes: number
  project: boolean
}

export type AxoExtensionSource = { type: 'folder'; path: string } | { type: 'git'; url: string; gitRef: string | null }

export interface AxoExtensionStage {
  stageId: string
  id: string
  adds: AxoExtensionAdds
  origin: string
  revision: string | null
  subject: string | null
}

export type AxoInstallOutcome =
  | { type: 'installed'; id: string }
  | { type: 'originChanged'; installed: string; offered: string }
  | { type: 'failed'; title: string; output: string | null }

export type BrowserColorScheme = 'auto' | 'dark' | 'light'

export interface BrowserConsoleEntry {
  seq: number
  level: string
  text: string
}

export interface BrowserNetworkEntry {
  seq: number
  method: string
  url: string
  status: number | null
  failure: string | null
}

export interface BrowserTelemetry {
  seq: number
  console: BrowserConsoleEntry[]
  network: BrowserNetworkEntry[]
}

export interface BrowserThemeSlot {
  polarity: 'dark' | 'light'
  cssVars: Record<string, string>
  colors: Record<string, string>
}

export interface BrowserThemeSync {
  activePolarity: 'dark' | 'light'
  dark: BrowserThemeSlot
  light: BrowserThemeSlot
}

export interface BrowserPresentedEvent {
  folderPath: string
  url: string
  title: string
  displayUrl?: string | null
  sessionId?: string | null
}

// --- Sharing & Published Artifacts ---

export type ShareHostSource = 'direct' | 'coordinator'

export interface ShareHostLimits {
  maxArtifactBytes: number
  maxFilesPerArtifact: number
  maxTotalBytes: number
  maxVersionsPerArtifact: number | null
  allowNeverExpire: boolean
}

export interface ShareHost {
  id: string
  name: string
  baseDomain: string
  addresses: string[]
  source: ShareHostSource
  isDefault: boolean
  declared: boolean
}

export interface ShareHostStatus {
  id: string
  connected: boolean
  route: MachineRoute | null
  error: string | null
  activeArtifacts: number
  usedBytes: number
  limits: ShareHostLimits | null
}

export type ArtifactCsp =
  { kind: 'selfContained' } | { kind: 'external'; connectSrc: string[]; imgSrc: string[]; scriptSrc: string[] }

export type ArtifactExpiry = 'hours24' | 'days7' | 'days30' | 'days90' | 'never'

export interface ArtifactFileEntry {
  path: string
  blake3: string
  size: number
  contentType: string
  isEntry: boolean
}

export interface ArtifactVersionInfo {
  version: number
  note: string | null
  totalBytes: number
  deltaBytes: number
  fileCount: number
  createdAt: string
}

export interface ArtifactSummary {
  hostId: string
  id: string
  title: string
  url: string
  customSlug: boolean
  csp: ArtifactCsp
  passwordProtected: boolean
  activeVersion: number
  totalBytes: number
  fileCount: number
  project: string | null
  publisherMachine: string
  sourceSessionId: string | null
  createdAt: string
  updatedAt: string
  expiresAt: string | null
  expiry: ArtifactExpiry
}

export interface ArtifactDetail {
  summary: ArtifactSummary
  spaFallback: boolean
  files: ArtifactFileEntry[]
  versions: ArtifactVersionInfo[]
  retentionLimit: number | null
}

export type ArtifactAuditSeverity = 'warning' | 'block'

export interface ArtifactAuditFinding {
  severity: ArtifactAuditSeverity
  kind: string
  path: string
  detail: string
}

export interface ArtifactAuditReport {
  findings: ArtifactAuditFinding[]
  scrubbedPaths: number
  hasEscalation: boolean
  escalationReasons: string[]
}

export interface ChatArtifactApproval {
  callId: string
  hostId: string
  hostName: string
  baseDomain: string
  existingId: string | null
  nextVersion: number
  title: string
  suggestedRandomId: string
  defaultExpiry: ArtifactExpiry
  csp: ArtifactCsp
  spaFallback: boolean
  files: ArtifactFileEntry[]
  totalBytes: number
  audit: ArtifactAuditReport
  allowAutoApprove: boolean
  autoApproveDefault: boolean
}

export interface ArtifactApproveInput {
  customSlug: string | null
  expiry: ArtifactExpiry
  password: string | null
  autoApprove: boolean
}

export interface ChatArtifactPublishResult {
  status: string
  hostId: string
  id: string | null
  url: string | null
  version: number | null
  title: string
  totalBytes: number
  deltaBytes: number
  fileCount: number
  autoApproved: boolean
  autoApproveEnabled: boolean
  passwordProtected: boolean
  csp: ArtifactCsp
  expiresAt: string | null
  declineReason: string | null
}

export type SecretPolicy = 'warnConfirm' | 'hardBlock'

export interface ShareSettings {
  defaultExpiry: ArtifactExpiry
  scrubLocalPaths: boolean
  secretPolicy: SecretPolicy
  allowAutoApprove: boolean
}
