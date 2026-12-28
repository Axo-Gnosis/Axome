import type {
  ChatBlock,
  ChatContent,
  ChatEntry,
  ChatEntryBody,
  ChatLive,
  ChatNestedToolCall,
  ChatServiceTier,
  ChatStepItem,
  ChatToolRun
} from '$lib/types/backend'
import { record } from '$lib/utils/record'

// One shared value so identity checks on `arguments` hold once the run is gone.
const NO_ARGUMENTS = Object.freeze({})

export type UserEntry = ChatEntry & { body: Extract<ChatEntryBody, { kind: 'user' }> }
export type AssistantEntry = ChatEntry & { body: Extract<ChatEntryBody, { kind: 'assistant' }> }
export type ToolResult = Extract<ChatEntryBody, { kind: 'toolResult' }>
/** `timestamp` is the entry's (null while streaming). */
type StepBase = { id: string; entryId: string | null; timestamp: string | null }
export type ToolStep = StepBase & {
  kind: 'tool'
  callId: string
  name: string
  arguments: unknown
  status: 'writing' | 'running' | 'done' | 'error'
  result: ToolResult | null
  /** The tool-result entry's timestamp. */
  endedAt: string | null
  output: ChatContent[]
  details: unknown
}
export type StepsStep = StepBase & {
  kind: 'steps'
  callId: string | null
  steps: ChatStepItem[]
}
export type Step =
  | ToolStep
  | StepsStep
  | (StepBase &
      (
        | { kind: 'text'; text: string; inToolUse: boolean }
        | { kind: 'thinking'; text: string; redacted: boolean }
        | Extract<ChatEntryBody, { kind: 'notice' | 'compaction' | 'branchSummary' | 'contextMoved' | 'backendChange' }>
      ))
export type Turn = {
  id: string
  user: UserEntry | null
  steps: Step[]
  assistants: AssistantEntry[]
  end: Extract<ChatEntryBody, { kind: 'runEnd' }> | null
  running: boolean
  startedAt: string | null
  endedAt: string | null
  /** The persona in effect at each of the turn's requests, consecutive repeats removed; null is Default. */
  personas: (string | null)[]
  /** The mode in effect at each of the turn's requests, consecutive repeats removed; null is no mode. */
  modes: (string | null)[]
  /** The tier chosen when the turn's last request ran. */
  tier: ChatServiceTier
}

// Keep live fields lazy: updating a command's output, for example, should
// invalidate its own renderer, not reconstruct every turn in the session.
function toolStep(
  base: StepBase,
  block: Extract<ChatBlock, { type: 'toolCall' }>,
  resultEntry: (ChatEntry & { body: ToolResult }) | undefined,
  run: ChatToolRun | undefined
): ToolStep {
  const result = resultEntry?.body ?? null
  let name = block.name
  if (name === 'call') {
    const args = record(block.arguments)
    const toolNameComplete = !block.partial || 'args' in args
    name =
      toolNameComplete && typeof args.tool === 'string' && args.tool.length > 0
        ? args.tool
        : run && run.name !== 'call'
          ? run.name
          : result && result.toolName !== 'call'
            ? result.toolName
            : 'call'
  }
  return {
    ...base,
    kind: 'tool',
    callId: block.id,
    name,
    get arguments() {
      if (block.name !== 'call' || name === 'call') return block.arguments
      const args = record(block.arguments)
      return 'args' in args && args.args !== undefined ? args.args : (run?.arguments ?? NO_ARGUMENTS)
    },
    status: result ? (result.isError ? 'error' : 'done') : block.partial ? 'writing' : 'running',
    result,
    endedAt: resultEntry?.timestamp ?? null,
    get details() {
      return result?.details ?? run?.details
    },
    get output() {
      return result?.content ?? run?.output ?? []
    }
  }
}

export type FinishedTurns = WeakMap<NonNullable<Turn['end']>, Turn>
type TranscriptBlock = ChatBlock & { visible?: boolean }

export function transcriptTurns(
  entries: ChatEntry[],
  streaming: TranscriptBlock[] | null,
  live: ChatLive,
  finished?: FinishedTurns
): Turn[] {
  const turns: Turn[] = []
  const results = new Map<string, ChatEntry & { body: ToolResult }>()
  const stepsByCallId = new Map<string, ChatEntry & { body: Extract<ChatEntryBody, { kind: 'steps' }> }>()
  const assistantToolCallIds = new Set<string>()
  for (const entry of entries) {
    if (entry.body.kind === 'toolResult') results.set(entry.body.callId, entry as ChatEntry & { body: ToolResult })
    else if (entry.body.kind === 'steps' && entry.body.callId)
      stepsByCallId.set(entry.body.callId, entry as ChatEntry & { body: Extract<ChatEntryBody, { kind: 'steps' }> })
    else if (entry.body.kind === 'assistant') {
      for (const block of entry.body.blocks) {
        if (block.type === 'toolCall') assistantToolCallIds.add(block.id)
      }
    }
  }
  if (streaming !== null) {
    for (const block of streaming) {
      if (block.type === 'toolCall') assistantToolCallIds.add(block.id)
    }
  }
  const isVisibleToolCall = (block: TranscriptBlock): boolean =>
    block.type === 'toolCall' && !(block.name === 'steps' && !results.get(block.id)?.body.isError)
  const toStepsStep = (
    entry: ChatEntry & { body: Extract<ChatEntryBody, { kind: 'steps' }> },
    callId: string | null
  ): StepsStep => ({
    id: entry.id,
    entryId: entry.id,
    timestamp: entry.timestamp,
    kind: 'steps',
    callId,
    steps: entry.body.steps
  })
  const runs = new Map(live.tools.map((run) => [run.callId, run]))
  let current: Turn | undefined
  // Replies recorded before axo stamped their setup fall back to the changes journaled before them.
  let agent: string | null = null
  let mode: string | null = null
  // The chosen tier, replayed for every reply: a reply's own tier is what the provider served.
  let tier: ChatServiceTier = 'standard'
  function start(user: UserEntry | null, timestamp: string | null = user?.timestamp ?? null): Turn {
    const turn: Turn = {
      id: user?.id ?? `turn:${turns.length}`,
      user,
      steps: [],
      assistants: [],
      end: null,
      running: false,
      startedAt: timestamp,
      endedAt: null,
      personas: [],
      modes: [],
      tier
    }
    turns.push(turn)
    return turn
  }
  function blocks(
    turn: Turn,
    content: TranscriptBlock[],
    entryId: string | null,
    timestamp: string | null,
    inToolUse: boolean
  ) {
    // Keyed by position in the turn, not by entry: a streamed message keeps its ID when it is committed,
    // so its blocks update in place instead of remounting (which empties them for a frame).
    const message = turn.assistants.length - (entryId === null ? 0 : 1)
    content.forEach((block, index) => {
      const base = { id: `${turn.id}:${message}:${index}`, entryId, timestamp }
      if (block.type === 'toolCall') {
        const matchedSteps = stepsByCallId.get(block.id)
        if (matchedSteps) {
          turn.steps.push(toStepsStep(matchedSteps, block.id))
          return
        }
        // Hide in-flight/successful `steps` tool calls so they never clutter the tool log.
        if (!isVisibleToolCall(block)) return
        turn.steps.push(toolStep(base, block, results.get(block.id), runs.get(block.id)))
      } else if (block.type === 'text') {
        // Blank signature blocks have nothing to display. A live block can
        // track visibility separately from the value read by its message.
        if (block.visible ?? block.text.trim())
          turn.steps.push({
            ...base,
            kind: 'text',
            inToolUse,
            get text() {
              return block.text
            }
          })
      } else {
        turn.steps.push({
          ...base,
          kind: 'thinking',
          get text() {
            return block.text
          },
          redacted: block.redacted
        })
      }
    })
  }
  for (const entry of entries) {
    const body = entry.body
    if (body.kind === 'user') {
      current = start(entry as UserEntry)
      continue
    }
    // Setup changes are not transcript content: they show in the next reply's footer.
    if (body.kind === 'agentChange') {
      agent = body.agent
      continue
    }
    if (body.kind === 'modeChange') {
      mode = body.mode
      continue
    }
    if (body.kind === 'serviceTierChange') {
      tier = body.serviceTier
      continue
    }
    if (body.kind === 'thinkingChange') {
      if (body.serviceTier !== null) tier = body.serviceTier
      continue
    }
    if (body.kind === 'modelChange') continue
    if (body.kind === 'steps' && body.callId && assistantToolCallIds.has(body.callId)) continue
    if (body.kind === 'steps' && current && current.end !== null) continue
    if (current && current.end !== null && (body.kind === 'assistant' || body.kind === 'notice')) {
      current = undefined
    }
    if (body.kind === 'toolResult') {
      if (current && current.end === null) current.endedAt = entry.timestamp
      continue
    }
    if (
      body.kind === 'notice' &&
      body.notice.kind === 'mail' &&
      current &&
      (current.user !== null || current.steps.length > 0)
    ) {
      current = start(null, entry.timestamp)
    }
    current ??= start(null, entry.timestamp)
    // Only the run's own entries time a reply; picker changes and maintenance recorded later don't.
    if (body.kind === 'assistant' || body.kind === 'notice' || body.kind === 'runEnd') current.endedAt = entry.timestamp
    if (body.kind === 'assistant') {
      current.assistants.push(entry as AssistantEntry)
      const persona = body.setup ? body.setup.agent : agent
      const ranMode = body.setup ? body.setup.mode : mode
      if (current.personas.at(-1) !== persona || !current.personas.length) current.personas.push(persona)
      if (current.modes.at(-1) !== ranMode || !current.modes.length) current.modes.push(ranMode)
      current.tier = tier
      const inToolUse = body.stopReason === 'toolUse' || body.blocks.some(isVisibleToolCall)
      blocks(current, body.blocks, entry.id, entry.timestamp, inToolUse)
    } else if (body.kind === 'runEnd') current.end = body
    else if (body.kind === 'steps') {
      current.steps.push(
        toStepsStep(entry as ChatEntry & { body: Extract<ChatEntryBody, { kind: 'steps' }> }, body.callId ?? null)
      )
    } else current.steps.push({ ...body, id: entry.id, entryId: entry.id, timestamp: entry.timestamp })
  }
  if (streaming !== null) {
    if (current && current.end !== null) current = undefined
    current ??= start(null)
    blocks(current, streaming, null, null, streaming.some(isVisibleToolCall))
  }
  // Activity `running` also covers standalone maintenance; an ended turn never resumes.
  if (current) current.running = live.running && current.end === null
  if (finished) {
    // Each snapshot starts a new cache. Within its append-only journal a run
    // end fixes the prefix, but maintenance may extend it and results can land late.
    for (const [index, turn] of turns.entries()) {
      if (!turn.end) continue
      const previous = finished.get(turn.end)
      if (turn.steps.some((step) => step.kind === 'tool' && (runs.has(step.callId) || !step.result))) continue
      if (
        previous &&
        previous.steps.length === turn.steps.length &&
        previous.steps.every((step) => step.kind !== 'tool' || results.get(step.callId)?.body === step.result)
      )
        turns[index] = previous
      else finished.set(turn.end, turn)
    }
  }
  return turns
}

export type SetupPart = { text: string; changed: boolean }
export type TurnSetup = {
  persona: SetupPart | null
  mode: SetupPart | null
  modelChanged: boolean
  thinkingChanged: boolean
}

/** True when `values` switched partway or starts somewhere other than where `before` ended. */
function setupChanged(values: (string | null)[], before: (string | null)[] | undefined): boolean {
  return !!before && (values.length > 1 || before.at(-1) !== values[0])
}

/** What a finished turn's footer says about persona and mode, and what differs from the reply before it. */
export function turnSetup(turns: Turn[], index: number): TurnSetup {
  const turn = turns[index]
  const last = turn?.assistants.at(-1)
  if (!last) return { persona: null, mode: null, modelChanged: false, thinkingChanged: false }
  let prev: Turn | undefined
  for (let at = index - 1; at >= 0 && !prev; at--) if (turns[at].assistants.length) prev = turns[at]
  const prevLast = prev?.assistants.at(-1)
  const personaChanged = setupChanged(turn.personas, prev?.personas)
  return {
    persona:
      turn.personas.some((persona) => persona !== null) || personaChanged
        ? { text: turn.personas.map((persona) => persona ?? 'Default').join(' → '), changed: personaChanged }
        : null,
    mode: turn.modes.some((mode) => mode !== null)
      ? {
          text: turn.modes.map((mode) => mode ?? 'no mode').join(' → '),
          changed: setupChanged(turn.modes, prev?.modes)
        }
      : null,
    modelChanged: !!prevLast && prevLast.body.model !== last.body.model,
    thinkingChanged: !!prevLast && prevLast.body.thinking !== last.body.thinking
  }
}

export type SetupChange = {
  key: 'persona' | 'mode' | 'model' | 'thinking' | 'tier'
  from: string | null
  to: string | null
}

/**
 * Picks no request has used yet, each with the value it replaces, in the order a revert applies them:
 * a persona can bring its own model, and a model switch can move effort and tier. While a turn runs,
 * that is what the running request uses; otherwise it is what the last reply ran with (empty before
 * the first reply). An unrecorded effort is never reported. A tier is pending only when the choice changed
 * since that baseline and the model would apply a different tier than the baseline got; a provider serving
 * a lower tier than requested is not a change.
 */
export function pendingSetup(turns: Turn[], live: ChatLive): SetupChange[] {
  const to = live.selected
  let from: {
    agent: string | null
    mode: string | null
    model: string | null
    thinking: string | null
    /** The tier requests got, and the tier that was chosen for them. */
    tier: ChatServiceTier | null
    chosenTier: ChatServiceTier | null
  }
  // Not `live.running`: that also covers standalone maintenance, when no request is in flight.
  if (turns.at(-1)?.running) {
    const used = live.effective
    from = { ...used, tier: used.appliedServiceTier, chosenTier: used.serviceTier }
  } else {
    const last = turns.findLast((turn) => turn.assistants.length > 0)
    const reply = last?.assistants.at(-1)?.body
    if (!last || reply?.kind !== 'assistant') return []
    from = {
      agent: last.personas.at(-1) ?? null,
      mode: last.modes.at(-1) ?? null,
      model: reply.model,
      thinking: reply.thinking,
      tier: reply.serviceTier,
      chosenTier: last.tier
    }
  }
  const changes: SetupChange[] = []
  if (to.agent !== from.agent) changes.push({ key: 'persona', from: from.agent, to: to.agent })
  if (to.mode !== from.mode) changes.push({ key: 'mode', from: from.mode, to: to.mode })
  if (to.model !== null && from.model !== null && to.model !== from.model)
    changes.push({ key: 'model', from: from.model, to: to.model })
  if (from.thinking !== null && to.thinking !== null && to.thinking !== from.thinking)
    changes.push({ key: 'thinking', from: from.thinking, to: to.thinking })
  if (
    to.serviceTier !== null &&
    from.chosenTier !== null &&
    to.serviceTier !== from.chosenTier &&
    to.appliedServiceTier !== from.tier
  )
    changes.push({ key: 'tier', from: from.chosenTier, to: to.appliedServiceTier })
  return changes
}

export type TurnEndNotice = { kind: 'failed'; text: string } | { kind: 'stopped' } | { kind: 'note'; text: string }

/** The one line that ends a turn; the first matching outcome wins. */
export function turnEndNotice(turn: Turn): TurnEndNotice | null {
  const end = turn.end
  const stops = turn.assistants.map((entry) => entry.body.stopReason)
  if (end?.outcome === 'failed' || stops.includes('error')) {
    const error = turn.assistants.findLast((entry) => entry.body.error)?.body.error
    return { kind: 'failed', text: end?.reason || error || 'The turn failed.' }
  }
  if (end?.outcome === 'aborted' || stops.includes('aborted')) return { kind: 'stopped' }
  if (end?.outcome === 'interrupted') return { kind: 'note', text: end.reason || 'The turn was interrupted.' }
  if (stops.includes('length')) return { kind: 'note', text: 'Stopped at the output token limit.' }
  return null
}

export function turnDurationMs(turn: Turn, now: number): number | null {
  if (turn.startedAt === null || (!turn.running && turn.endedAt === null)) return null
  const start = Date.parse(turn.startedAt)
  const end = turn.running ? now : Date.parse(turn.endedAt!)
  return Number.isFinite(start) && Number.isFinite(end) ? Math.max(0, end - start) : null
}

function assistantPromptTokens(entry: AssistantEntry): number | null {
  const usage = entry.body.usage
  const prompt = usage.input + usage.cacheRead + usage.cacheWrite
  const tokens = prompt > 0 ? prompt : usage.totalTokens
  return tokens > 0 ? tokens : null
}

/**
 * Estimates post-compaction context tokens for a compaction checkpoint from the first
 * subsequent assistant request or, for the latest checkpoint, `liveContextTokens`.
 */
export function compactionTokensAfter(
  turns: Turn[],
  turnIndex: number,
  stepId: string,
  liveContextTokens: number | null | undefined
): number | null {
  const turn = turns[turnIndex]
  if (!turn) return null
  const stepIndex = turn.steps.findIndex((step) => step.id === stepId)
  if (stepIndex === -1) return null

  // Same-turn assistant entry after compaction.
  const assistantById = new Map(turn.assistants.map((assistant) => [assistant.id, assistant]))
  for (let i = stepIndex + 1; i < turn.steps.length; i++) {
    const step = turn.steps[i]
    if (step.kind === 'compaction') return null
    if (step.entryId) {
      const assistant = assistantById.get(step.entryId)
      if (assistant) {
        const tokens = assistantPromptTokens(assistant)
        if (tokens !== null) return tokens
      }
    }
  }

  // First assistant response in any subsequent turn before another compaction.
  for (let t = turnIndex + 1; t < turns.length; t++) {
    const later = turns[t]
    if (later.steps.some((step) => step.kind === 'compaction')) {
      return later.assistants[0] ? assistantPromptTokens(later.assistants[0]) : null
    }
    if (later.assistants[0]) {
      const tokens = assistantPromptTokens(later.assistants[0])
      if (tokens !== null) return tokens
    }
  }

  return liveContextTokens && liveContextTokens > 0 ? liveContextTokens : null
}

export function nestedToolStep(rootCallId: string, item: ChatNestedToolCall): ToolStep {
  const content = item.text ? [{ type: 'text' as const, text: item.text }] : []
  return {
    kind: 'tool',
    id: `nested:${rootCallId}:${item.id}`,
    entryId: item.id,
    timestamp: item.timestamp,
    callId: item.callId,
    name: item.name,
    arguments: item.arguments,
    status: item.isError ? 'error' : 'done',
    result: {
      kind: 'toolResult',
      callId: item.callId,
      toolName: item.name,
      content,
      isError: item.isError,
      details: item.details,
      deliverables: [],
      durationMs: item.durationMs
    },
    endedAt: item.timestamp,
    output: content,
    details: item.details
  }
}
