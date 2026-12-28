import { backend } from '$lib/api/backend'
import { outcomeUnknown } from '$lib/api/client.protocol'
import type { StreamHandle } from '$lib/api/client.streams'
import { notify } from '$lib/features/notifications/state.svelte'
import { createExtensionsState, type ExtensionsState } from '$lib/features/settings/state/extensions.svelte'
import type {
  ChatAnswer,
  ChatBackend,
  ChatBlock,
  ChatBlocked,
  ChatCapabilities,
  ChatChanges,
  ChatEntry,
  ChatEvent,
  ChatForkInfo,
  ChatJobOutput,
  ChatPart,
  ChatPlanThen,
  ChatQueued,
  ChatState
} from '$lib/types/backend'
import { getErrorMessage, isHostUnavailable } from '$lib/utils/client-error'
import { hostOf, hostRootKey } from '$lib/utils/location'
import { changeGroups } from './changes'
import { transcriptTurns, type SetupChange, type FinishedTurns, type Turn } from './turns'
import { askEdits, askKey, createAskDraft, validAskBlocks, type AskDraft } from './elements/ask/askDocument'
import { getChatModels, loadChatModels, MODELS_HINT } from './models.svelte'
import { CONTENT_LIMIT, CONTENT_LIMIT_MESSAGE, contentBytes, hasContent, prependQueuedParts } from './parts/parts'

type ChatTarget =
  | { kind: 'attach-or-create'; folderPath: string; sessionId: string | null }
  | { kind: 'observe-existing'; folderPath: string; sessionId: string }

export interface ChatCallbacks {
  onSessionId: (sessionId: string) => void
  onMissing: () => void
  onInfo: (title: string | null, icon: string | null) => void
  onChild: () => void
}

type JobOutputEvent = Extract<ChatEvent, { type: 'jobOutput' }>

function mergeJobOutput(prev: ChatJobOutput | undefined, event: JobOutputEvent): ChatJobOutput {
  const chunks = event.reset || !prev ? [] : prev.chunks.map((chunk) => ({ ...chunk }))
  for (const chunk of event.output.chunks) {
    const last = chunks.at(-1)
    if (last?.stream === chunk.stream) last.text += chunk.text
    else chunks.push({ ...chunk })
  }
  const MAX_CHARS = 131_072
  let excess = chunks.reduce((sum, chunk) => sum + chunk.text.length, 0) - MAX_CHARS
  const clamped = excess > 0
  while (excess > 0 && chunks.length) {
    const first = chunks[0]
    if (first.text.length <= excess) {
      excess -= first.text.length
      chunks.shift()
    } else {
      // Don't leave a low surrogate at the capped head.
      const code = first.text.charCodeAt(excess)
      first.text = first.text.slice(excess + (code >= 0xdc00 && code <= 0xdfff ? 1 : 0))
      break
    }
  }
  return {
    chunks,
    captureFailed: event.output.captureFailed,
    truncated: event.reset ? event.output.truncated : prev?.truncated || event.output.truncated || clamped,
    done: event.output.done
  }
}

// A journal entry is final on arrival. Only its containing list changes; don't
// turn every block, tool argument and result in history into reactive state.
function attachedState({ entries: initial, ...snapshot }: ChatState) {
  let entries = $state.raw(initial)
  const finished: FinishedTurns = new WeakMap()
  return {
    ...snapshot,
    finished,
    get entries() {
      return entries
    },
    append(entry: ChatEntry) {
      entries = [...entries, entry]
    }
  }
}

export class ChatController {
  readonly folderPath: string
  readonly #callbacks: ChatCallbacks | undefined
  #sessionId = $state<string | null>(null)
  #observeExisting: boolean
  #creating: Promise<string> | null = null
  state = $state<ReturnType<typeof attachedState> | null>(null)
  // A text block first enters the list when it has something to show. Once
  // visible, its consumer reads its growing text without invalidating the list.
  readonly #stream = $derived(
    this.state?.streaming?.map((block) => {
      if (block.type !== 'text') return block
      const visible = $derived(/\S/.test(block.text))
      return {
        type: 'text' as const,
        get visible() {
          return visible
        },
        get text() {
          return block.text
        }
      }
    })
  )
  #pendingPrompt = $state.raw<ChatEntry | null>(null)
  readonly turns = $derived.by(() => {
    const chat = this.state
    if (!chat) return []
    const pending = this.#pendingPrompt
    const entries =
      pending &&
      !chat.entries.some(
        (entry) =>
          entry.body.kind === 'user' &&
          pending.body.kind === 'user' &&
          entry.body.requestId != null &&
          entry.body.requestId === pending.body.requestId
      )
        ? [...chat.entries, pending]
        : chat.entries
    return transcriptTurns(entries, this.#stream ?? null, chat.live, chat.finished)
  })
  /** Accepted mode results by the `yield` call id they came from, read from the `modeChange` that recorded them. */
  readonly acceptedResults = $derived(
    new Map(
      (this.state?.entries ?? []).flatMap((entry) =>
        entry.body.kind === 'modeChange' && entry.body.accepted
          ? [[entry.body.accepted.callId, entry.body.accepted.result] as const]
          : []
      )
    )
  )
  readonly personas = $derived.by(() => {
    const chat = this.state
    return chat && !chat.isChild
      ? chat.toolbox.agents.filter((agent) => !agent.team && (agent.runAs === 'root' || agent.runAs === 'any'))
      : []
  })
  connection = $state<'detached' | 'attaching' | 'live' | 'reconnecting' | 'closed'>('detached')
  error = $state<string | null>(null)
  draft = $state<ChatPart[]>([])
  editing = $state<{ entryId: string; anchor: string | null; parts: ChatPart[] } | null>(null)
  jobOutputs = $state<Record<string, ChatJobOutput>>({})
  /** What the chat and its descendants changed on disk, overall and per turn id; null until first loaded. */
  changes = $state.raw<ChatChanges | null>(null)
  #changesTimer: ReturnType<typeof setTimeout> | null = null
  #changesSeq = 0
  askDrafts = $state<Record<string, AskDraft>>({})
  #extensions = $state.raw<ExtensionsState | null>(null)
  readonly #extensionsFolder = $derived.by(() => (this.state && !this.readOnly ? this.folderPath : null))
  #dismissedDiagnostics = $state.raw<string[]>([])
  #askSessionId: string | null = null
  #seed = $state.raw<{ parts: ChatPart[]; sending: boolean } | null>(null)
  #seedOffered = false
  #ready = false
  #handle: StreamHandle<void> | null = null
  #generation = 0
  #closing = false
  #draftMoves = $state(0)
  #submitting = 0
  // An ACK or lost reply can precede the first journal entry. Neither proves the session is empty.
  #submitted = false
  #sendSeq = 0
  #pendingSends = $state.raw<number[]>([])
  #attachId = $state<string | null>(null)
  #watchSeq = 0
  #watchChain: Promise<void> = Promise.resolve()
  // The job this attachment watches; `pending` buffers deltas until the tail response lands.
  #watch: { jobId: string; pending: JobOutputEvent[] | null } | null = null

  constructor(target: ChatTarget, callbacks?: ChatCallbacks) {
    this.folderPath = target.folderPath
    this.#sessionId = target.sessionId
    this.#observeExisting = target.kind === 'observe-existing'
    this.#callbacks = callbacks
  }

  get sessionId(): string | null {
    return this.#sessionId
  }

  observeAsChild(): void {
    if (this.#observeExisting) return
    this.#observeExisting = true
    this.#callbacks?.onChild()
  }

  /** One delivery attempt per seeded item, including across reconnects and session replacement. */
  offerSeed(parts: ChatPart[]): void {
    if (this.#seedOffered) return
    this.#seedOffered = true
    this.#seed = { parts, sending: false }
    void this.#sendSeedIfReady()
  }

  async #sendSeedIfReady(): Promise<void> {
    // The transport can become ready before or after the snapshot arrives.
    if (!this.#seed || this.#seed.sending || !this.#ready || this.connection !== 'live') return
    const { parts } = this.#seed
    this.#seed = { parts, sending: true }
    // Sent directly: the draft may already hold what the user typed while the chat connected.
    const sent = await this.#withSession((folder, id) => this.#deliver(folder, id, parts))
    // A failed seed lands in the composer for a manual retry, ahead of anything typed.
    if (!sent) this.draft = prependQueuedParts(parts, this.draft)
    this.#seed = null
  }

  /** Inputs still owned by this window. Only consent needs to serialize the values. */
  get unsentWork(): Record<string, unknown> {
    const work: Record<string, unknown> = {}
    if (hasContent(this.draft)) work.draft = this.draft
    if (this.editing) work['message edit'] = this.editing
    if (this.#seed) work['plan message'] = this.#seed
    if (this.#pendingSends.length) work['pending send'] = this.#pendingSends
    const asks = Object.entries(this.askDrafts).flatMap(([key, draft]) => {
      const edits = askEdits(draft)
      return edits.length ? [{ key, edits }] : []
    })
    if (asks.length) work['Ask answers'] = asks
    return work
  }

  get hasUnsentWork(): boolean {
    return Object.keys(this.unsentWork).length > 0
  }

  get busy(): boolean {
    return !!this.state && (this.state.live.running || this.state.live.maintenance !== null)
  }

  get attachId(): string | null {
    return this.#attachId
  }

  get readOnly(): boolean {
    return this.state?.readOnly ?? false
  }

  /** Why the chat is read-only although it is not Done: its folder is gone, or it could not open. */
  get blocked(): ChatBlocked | null {
    return this.state?.blocked ?? null
  }

  get backend(): ChatBackend | undefined {
    return this.state?.backend
  }

  get capabilities(): ChatCapabilities | undefined {
    return this.state?.capabilities
  }

  get extensions(): ExtensionsState | null {
    return this.#extensions
  }

  holdExtensions(): (() => void) | undefined {
    const folderPath = this.#extensionsFolder
    if (!folderPath) return
    const state = createExtensionsState(hostRootKey(folderPath), folderPath)
    this.#extensions = state
    return () => {
      if (this.#extensions === state) this.#extensions = null
      state.release()
    }
  }

  get extensionDiagnostics(): string[] {
    return [...new Set(this.state?.extensionDiagnostics)].filter((line) => !this.#dismissedDiagnostics.includes(line))
  }

  dismissExtensionDiagnostic(diagnostic: string): void {
    this.#dismissedDiagnostics = [...this.#dismissedDiagnostics, diagnostic]
  }

  #reconcileExtensionDiagnostics(): void {
    if (this.#dismissedDiagnostics.length) {
      this.#dismissedDiagnostics = this.#dismissedDiagnostics.filter((line) =>
        this.state?.extensionDiagnostics.includes(line)
      )
    }
  }

  async attach(): Promise<void> {
    if (this.#closing) return
    this.release()
    const folderPath = this.folderPath
    if (!folderPath) return
    let sessionId = this.sessionId
    this.error = null
    // A reconnect keeps the transcript it shows until the new snapshot replaces it.
    if (this.state?.sessionId !== sessionId) this.state = null
    this.connection = 'attaching'
    const generation = this.#generation
    try {
      if (!sessionId) {
        await loadChatModels(folderPath)
        if (generation !== this.#generation || this.#closing) return
        const { catalog, error } = getChatModels(folderPath)
        const model = catalog?.defaultModel ?? catalog?.models[0]?.selector
        if (!catalog || !model) throw new Error(error ?? `No axo models are available. ${MODELS_HINT}`)
        this.#creating ??= backend.chat
          .create(folderPath, model, catalog.defaultThinking, catalog.defaultServiceTier)
          .catch((error) => {
            this.#creating = null
            throw error
          })
        // Concurrent attaches share creation, but only the current one may bind or open a stream.
        sessionId = await this.#creating
        if (generation !== this.#generation) return
        this.#creating = null
        this.#sessionId = sessionId
        this.#callbacks?.onSessionId(sessionId)
        if (generation !== this.#generation) return
      }
      const attachId = crypto.randomUUID()
      this.#attachId = attachId
      const handle = backend.chat.attach(
        { attachId, folderPath, sessionId },
        {
          onEvent: (event) => {
            if (generation === this.#generation) this.apply(event)
          }
        }
      )
      this.#handle = handle
      await handle.ready
      if (generation === this.#generation) {
        this.#ready = true
        await this.#sendSeedIfReady()
      }
    } catch (error) {
      if (generation !== this.#generation) return
      this.#attachId = null
      this.connection = 'closed'
      this.error = getErrorMessage(error)
      throw error
    }
  }

  /** Replaces a session the service no longer has with a new one, keeping the composer and folder. */
  recreateSession(): Promise<void> {
    this.#submitted = false
    this.#sessionId = null
    // attach stores the failure for the closed-connection status line.
    return this.attach().catch(() => {})
  }

  apply(event: ChatEvent): void {
    switch (event.type) {
      case 'snapshot':
        if (this.state?.sessionId !== event.state.sessionId) {
          this.#dismissedDiagnostics = []
          this.changes = null
          this.#pendingPrompt = null
        } else if (
          this.#pendingPrompt?.body.kind === 'user' &&
          event.state.entries.some(
            (entry) =>
              entry.body.kind === 'user' &&
              entry.body.requestId != null &&
              entry.body.requestId ===
                (this.#pendingPrompt?.body.kind === 'user' ? this.#pendingPrompt.body.requestId : null)
          )
        ) {
          this.#pendingPrompt = null
        }
        this.state = attachedState(event.state)
        // Also after branch navigation, which changes the answer without a file event.
        this.#refreshChanges(0)
        this.#reconcileAsks()
        this.#reconcileExtensionDiagnostics()
        this.connection = 'live'
        this.error = null
        if (event.state.isChild) this.observeAsChild()
        this.#callbacks?.onInfo(event.state.live.title, event.state.live.icon)
        void this.#sendSeedIfReady()
        break
      case 'entry':
        if (this.state) {
          this.state.append(event.entry)
          if (
            event.entry.body.kind === 'user' &&
            this.#pendingPrompt?.body.kind === 'user' &&
            event.entry.body.requestId != null &&
            event.entry.body.requestId === this.#pendingPrompt.body.requestId
          ) {
            this.#pendingPrompt = null
          }
          if (event.entry.body.kind === 'assistant') this.state.streaming = null
        }
        break
      case 'live':
        if (this.state) {
          const filesChanged = this.state.live.filesRevision !== event.live.filesRevision
          this.state.live = event.live
          if (!event.live.running && !event.live.maintenance && this.#submitting === 0) {
            this.#pendingPrompt = null
          }
          this.#reconcileAsks()
          if (filesChanged) this.#refreshChanges(250)
        }
        this.#callbacks?.onInfo(event.live.title, event.live.icon)
        break
      case 'sessionTools':
        if (this.state) this.state.sessionTools = event.tools
        break
      case 'extensionCatalog':
        if (this.state) {
          this.state.commands = event.commands
          this.state.toolOrigins = event.toolOrigins
          this.state.extensionDiagnostics = event.diagnostics
          this.state.toolbox = event.toolbox
          this.#reconcileExtensionDiagnostics()
        }
        break
      case 'delta': {
        if (!this.state) break
        const delta = event.delta
        if (delta.type === 'start') {
          this.state.streaming = []
        } else if (delta.type === 'toolOutput') {
          const tool = this.state.live.tools.find((candidate) => candidate.callId === delta.callId)
          if (tool) {
            tool.output = delta.content
            tool.details = delta.details
          }
        } else if (delta.type === 'nestedProgress') {
          const list = this.state.live.nestedCalls
          const idx = list.findIndex((item) => item.rootCallId === delta.progress.rootCallId)
          if (idx >= 0) list[idx] = delta.progress
          else list.push(delta.progress)
        } else {
          const blocks = this.state.streaming
          if (!blocks || delta.index > blocks.length) break
          if (delta.type === 'toolCall') {
            const block: ChatBlock = {
              type: 'toolCall',
              id: delta.id,
              name: delta.name,
              arguments: delta.arguments,
              partial: delta.partial
            }
            const previous = blocks[delta.index]
            if (!previous) blocks.push(block)
            else if (previous.type === 'toolCall' && previous.id === block.id && previous.name === block.name) {
              previous.arguments = block.arguments
              previous.partial = block.partial
            } else blocks[delta.index] = block
          } else if (delta.index === blocks.length) {
            blocks.push(
              delta.type === 'text'
                ? { type: 'text', text: delta.text }
                : { type: 'thinking', text: delta.text, redacted: false }
            )
          } else {
            const block = blocks[delta.index]
            if (block.type === delta.type && (block.type === 'text' || block.type === 'thinking')) {
              block.text += delta.text
            }
          }
        }
        break
      }
      case 'jobOutput': {
        const watch = this.#watch
        if (watch?.jobId !== event.jobId) break
        if (watch.pending) watch.pending.push(event)
        else this.jobOutputs = { [event.jobId]: mergeJobOutput(this.jobOutputs[event.jobId], event) }
        break
      }
      case 'error':
        notify.error('axo', event.message)
        break
      case 'backendChanged':
        if (this.state) {
          this.state.backend = event.backend
          this.state.capabilities = event.capabilities
        }
        break
      case 'selectionKept':
        notify.warning(`Kept the current selection instead of ${event.requested}`, event.reason)
        break
      case 'closed':
        if (this.#closing) return
        this.connection = 'closed'
        this.error = event.message || (event.missing ? 'The axo session no longer exists.' : null)
        if (event.missing) this.#callbacks?.onMissing()
        break
      case 'reconnecting':
        this.connection = 'reconnecting'
        break
    }
  }

  #reconcileAsks(): void {
    const sessionId = this.state?.sessionId ?? null
    if (this.#askSessionId !== sessionId) {
      this.#askSessionId = sessionId
      this.askDrafts = {}
    }
    const pending = new Set<string>()
    for (const ask of this.state?.live.questions ?? []) {
      const key = askKey(ask.callId)
      if (!validAskBlocks(ask.blocks)) continue
      pending.add(key)
      const draft = this.askDrafts[key]
      if (!draft || JSON.stringify(draft.blocks) !== JSON.stringify(ask.blocks))
        this.askDrafts[key] = createAskDraft(ask.blocks)
    }
    for (const key of Object.keys(this.askDrafts)) {
      if (!pending.has(key)) delete this.askDrafts[key]
    }
  }

  /** Reloads `changes` now, or once after `delayMs` however many times it is asked meanwhile. */
  #refreshChanges(delayMs: number): void {
    if (delayMs > 0 && this.#changesTimer !== null) return
    if (this.#changesTimer !== null) clearTimeout(this.#changesTimer)
    this.#changesTimer = null
    if (delayMs === 0) void this.#loadChanges()
    else {
      this.#changesTimer = setTimeout(() => {
        this.#changesTimer = null
        void this.#loadChanges()
      }, delayMs)
    }
  }

  async #loadChanges(): Promise<void> {
    const sessionId = this.state?.sessionId
    if (!sessionId) return
    // ponytail: overlapping queries during a burst are discarded by seq, not cancelled
    const seq = ++this.#changesSeq
    try {
      const changes = await backend.chat.changes(this.folderPath, sessionId, changeGroups(this.turns))
      if (seq === this.#changesSeq && this.state?.sessionId === sessionId) this.changes = changes
    } catch (cause) {
      console.warn('Loading file changes failed', cause)
    }
  }

  get relocating(): boolean {
    return this.#draftMoves > 0
  }

  get hasJournal(): boolean {
    return this.turns.length > 0
  }

  holdDraftMove(): () => void {
    this.#draftMoves++
    return () => {
      this.#draftMoves--
      // A committed move releases the old controller. If focus was cancelled after close,
      // the retained composer needs a replacement session in its original folder.
      if (!this.relocating && this.#closing) {
        this.#closing = false
        void this.recreateSession()
      }
    }
  }

  assertMovableDraft(): void {
    if (this.hasJournal) throw new Error('The chat already has messages.')
    if (this.#submitting || this.#seed || this.#submitted) throw new Error('Wait for the message to finish sending.')
  }

  async closeDraft(approved: () => boolean): Promise<void> {
    this.assertMovableDraft()
    const generation = this.#generation
    const sessionId = this.sessionId ?? (this.#creating && (await this.#creating))
    if (generation !== this.#generation || !approved()) throw new Error('The draft changed.')
    this.assertMovableDraft()
    this.#closing = true
    try {
      if (sessionId) await backend.chat.close(this.folderPath, sessionId)
      this.assertMovableDraft()
    } catch (error) {
      this.#closing = false
      throw error
    }
  }

  /** Steers a running turn when mid-turn steer is supported, queues follow-up otherwise, or starts a turn. */
  async #deliver(folder: string, id: string, parts: ChatPart[]): Promise<unknown> {
    if (this.state?.live.running) {
      return this.capabilities?.canSteerMidTurn === false
        ? backend.chat.followUp(folder, id, parts)
        : backend.chat.steer(folder, id, parts)
    }
    const requestId = crypto.randomUUID()
    const pending: ChatEntry = {
      id: `pending:${requestId}`,
      timestamp: new Date().toISOString(),
      body: {
        kind: 'user',
        parts,
        anchor: null,
        siblings: [],
        from: null,
        keywords: [],
        requestId
      }
    }
    if (this.sessionId === id) this.#pendingPrompt = pending
    try {
      return await backend.chat.prompt(folder, id, requestId, parts)
    } catch (error) {
      const uncertain = outcomeUnknown(error) || isHostUnavailable(error, hostOf(folder))
      if (!uncertain && this.#pendingPrompt === pending) this.#pendingPrompt = null
      throw error
    }
  }

  async send(): Promise<void> {
    return this.#submitDraft((folder, id, parts) => this.#deliver(folder, id, parts))
  }

  async #submitDraft(operation: (folder: string, id: string, parts: ChatPart[]) => Promise<unknown>): Promise<void> {
    const parts = this.draft
    if (!this.#validateParts(parts)) return
    const generation = this.#generation
    const result = await this.#withSession(this.#composerAction((folder, id) => operation(folder, id, parts), parts))
    const sameChat = generation === this.#generation
    if (result && sameChat && this.draft === parts) this.draft = []
  }

  #composerAction(operation: (folder: string, id: string) => Promise<unknown>, parts?: ChatPart[]) {
    return async (folder: string, id: string) => {
      if (this.relocating || this.#closing) throw new Error('The draft is moving to another folder.')
      this.#submitting++
      const sendId = parts?.length ? ++this.#sendSeq : null
      if (sendId !== null) this.#pendingSends = [...this.#pendingSends, sendId]
      try {
        if (this.readOnly && !this.state?.isChild) await backend.chat.resume(folder, id)
        await operation(folder, id)
        if (sendId !== null && this.sessionId === id) this.#submitted = true
      } catch (error) {
        // The relay also reports a lost reply as hostUnavailable.
        const uncertain = outcomeUnknown(error) || isHostUnavailable(error, hostOf(folder))
        if (sendId !== null && this.sessionId === id && uncertain) this.#submitted = true
        throw error
      } finally {
        if (sendId !== null) this.#pendingSends = this.#pendingSends.filter((id) => id !== sendId)
        this.#submitting--
      }
    }
  }

  #validateParts(parts: ChatPart[]): boolean {
    if (!hasContent(parts)) return false
    if (contentBytes(parts) > CONTENT_LIMIT) {
      notify.error('Attachment too large', CONTENT_LIMIT_MESSAGE)
      return false
    }
    return true
  }

  /** Runs a catalog command; resolves to its error message, or null once it ran or began. */
  runCommand(name: string, args: Record<string, unknown>): Promise<string | null> {
    return this.#attempt(this.#composerAction((folder, id) => backend.chat.runCommand(folder, id, name, args)))
  }

  /** Switches the persona; null selects Default. Resolves to the error message, or null. */
  setAgent(agent: string | null): Promise<string | null> {
    return this.#attempt((folder, id) => backend.chat.setAgent(folder, id, agent))
  }

  /** Enters a mode (null exits) and submits `parts` when non-empty. Resolves to the error message, or null. */
  setMode(mode: string | null, parts: ChatPart[] = []): Promise<string | null> {
    return this.#attempt(this.#composerAction((folder, id) => backend.chat.setMode(folder, id, mode, parts), parts))
  }

  /** Puts back what the running request uses, or what the last reply ran with, in `pendingSetup` order. Resolves to the first error message, or null. */
  async revertSetup(changes: SetupChange[]): Promise<string | null> {
    for (const { key, from } of changes) {
      const error = await (key === 'persona'
        ? this.setAgent(from)
        : key === 'mode'
          ? this.setMode(from)
          : key === 'model'
            ? this.runCommand('model', { model: from })
            : key === 'thinking'
              ? this.runCommand('thinking', { level: from })
              : this.runCommand('tier', { tier: from }))
      if (error) return error
    }
    return null
  }

  /** Names the chat; null clears the name. Resolves to the error message, or null. */
  setTitle(title: string | null): Promise<string | null> {
    return this.#attempt((folder, id) => backend.chat.setTitle(folder, id, title))
  }

  /** Sets the chat's icon; null clears it. Resolves to the error message, or null. */
  setIcon(icon: string | null): Promise<string | null> {
    return this.#attempt((folder, id) => backend.chat.setIcon(folder, id, icon))
  }

  /** Asks the model for a new title and icon. Resolves to the error message, or null. */
  regenerateTitle(): Promise<string | null> {
    return this.#attempt((folder, id) => backend.chat.regenerateTitle(folder, id))
  }

  /** Accepts a reviewed mode result. Resolves to the error message, or null. */
  acceptResult(callId: string): Promise<string | null> {
    return this.#attempt((folder, id) => backend.chat.acceptResult(folder, id, callId))
  }

  /** Sends a reviewed mode result back with feedback. Resolves to the error message, or null. */
  reviseResult(callId: string, feedback: string): Promise<string | null> {
    return this.#attempt((folder, id) => backend.chat.reviseResult(folder, id, callId, feedback))
  }

  /** Saves a reviewed plan under the plans directory and accepts it; resolves to the saved path or the error message. */
  async acceptPlan(callId: string, saveAs: string, then: ChatPlanThen): Promise<{ path: string } | { error: string }> {
    let path = ''
    const error = await this.#attempt(async (folder, id) => {
      path = await backend.chat.acceptPlan(folder, id, callId, saveAs, then)
    })
    return error === null ? { path } : { error }
  }

  /** Like `#withSession`, but requires a live connection and hands the error message to the caller. */
  async #attempt(operation: (folderPath: string, sessionId: string) => Promise<unknown>): Promise<string | null> {
    const folderPath = this.folderPath
    const sessionId = this.sessionId
    if (!folderPath || !sessionId || this.connection !== 'live') return 'The chat is not connected.'
    try {
      await operation(folderPath, sessionId)
      return null
    } catch (error) {
      return getErrorMessage(error)
    }
  }

  async #withSession<T>(
    operation: (folderPath: string, sessionId: string) => Promise<T>
  ): Promise<{ value: T } | null> {
    const folderPath = this.folderPath
    const sessionId = this.sessionId
    if (!folderPath || !sessionId) return null
    try {
      return { value: await operation(folderPath, sessionId) }
    } catch (error) {
      notify.error('axo', getErrorMessage(error))
      return null
    }
  }

  async followUp(): Promise<void> {
    return this.#submitDraft((folder, id, parts) => backend.chat.followUp(folder, id, parts))
  }

  /** Cancels one queued steer or follow-up; returns its parts, or null if already delivered or failed. */
  async withdraw(submissionId: string): Promise<ChatPart[] | null> {
    const folderPath = this.folderPath
    const sessionId = this.sessionId
    if (!folderPath || !sessionId) return null
    try {
      return await backend.chat.withdraw(folderPath, sessionId, submissionId)
    } catch (error) {
      if ((error as { kind?: unknown } | null)?.kind === 'not_found') return null
      notify.error('axo', getErrorMessage(error))
      return null
    }
  }

  /** Withdraws a queued message and prepends it above the current composer draft. */
  async editQueued(item: ChatQueued): Promise<boolean> {
    const generation = this.#generation
    const parts = await this.withdraw(item.submissionId)
    if (!parts || generation !== this.#generation) return false
    this.draft = prependQueuedParts(parts, this.draft)
    return true
  }

  /** Promotes a follow-up to a steer, interrupts to send a steer now, or resumes held items. */
  async sendQueuedNow(item: ChatQueued): Promise<void> {
    if (item.kind === 'followUp') {
      await this.#withSession((folder, id) => backend.chat.promote(folder, id, item.submissionId))
      return
    }
    const live = this.state?.live
    if (live?.autoPaused && !live.running) return this.resumeWakes()
    await this.#withSession((folder, id) => backend.chat.sendNow(folder, id))
  }

  async stop(): Promise<void> {
    const folderPath = this.folderPath
    const sessionId = this.sessionId
    // The caller handles abort failures.
    if (folderPath && sessionId) await backend.chat.abort(folderPath, sessionId)
  }

  async answer(callId: string, answers: ChatAnswer[]): Promise<string | null> {
    return this.#attempt((folder, id) => backend.chat.answer(folder, id, callId, answers))
  }

  async dismiss(callId: string): Promise<void> {
    await this.#withSession((folder, id) => backend.chat.dismiss(folder, id, callId))
  }

  async background(callId: string): Promise<boolean> {
    const folderPath = this.folderPath
    const sessionId = this.sessionId
    if (!folderPath || !sessionId) return false
    try {
      return await backend.chat.background(folderPath, sessionId, callId)
    } catch (error) {
      notify.error('axo', getErrorMessage(error))
      return false
    }
  }

  async killJob(jobId: string): Promise<boolean> {
    const folderPath = this.folderPath
    const sessionId = this.sessionId
    if (!folderPath || !sessionId) return false
    try {
      return await backend.chat.killJob(folderPath, sessionId, jobId)
    } catch (error) {
      notify.error('axo', getErrorMessage(error))
      return false
    }
  }

  async resumeWakes(): Promise<void> {
    await this.#withSession((folder, id) => backend.chat.resumeWakes(folder, id))
  }

  async resume(): Promise<void> {
    await this.#withSession((folder, id) => backend.chat.resume(folder, id))
  }

  watchJob(jobId: string | null): Promise<void> {
    const seq = ++this.#watchSeq
    this.#watchChain = this.#watchChain.then(() => this.#runWatch(seq, jobId))
    return this.#watchChain
  }

  async #runWatch(seq: number, jobId: string | null): Promise<void> {
    // Superseded before it was sent: the newer call replaces the server-side watcher itself.
    if (seq !== this.#watchSeq) return
    const attachId = this.#attachId
    const folderPath = this.folderPath
    const sessionId = this.sessionId
    if (!attachId || !folderPath || !sessionId) return
    const watch = jobId ? { jobId, pending: [] as JobOutputEvent[] | null } : null
    this.#watch = watch
    const kept = jobId ? this.jobOutputs[jobId] : undefined
    this.jobOutputs = jobId && kept ? { [jobId]: kept } : {}
    try {
      const out = await backend.chat.watchJob(folderPath, sessionId, attachId, jobId)
      if (this.#attachId !== attachId || this.#watch !== watch || !watch) return
      let output = out ?? undefined
      for (const event of watch.pending ?? []) output = mergeJobOutput(output, event)
      watch.pending = null
      if (output) this.jobOutputs = { [watch.jobId]: output }
    } catch (error) {
      if (watch) watch.pending = null
      if (this.#attachId !== attachId) return
      notify.error('axo', getErrorMessage(error))
    }
  }

  startEdit(entry: ChatEntry): void {
    if (entry.body.kind !== 'user') return
    this.editing = {
      entryId: entry.id,
      anchor: entry.body.anchor,
      parts: entry.body.parts.map((part) => ({ ...part }))
    }
  }

  cancelEdit(): void {
    this.editing = null
  }

  async submitEdit(): Promise<void> {
    const editing = this.editing
    if (!editing || !this.#validateParts(editing.parts)) return
    const result = await this.#withSession(async (folder, id) => {
      await backend.chat.navigate(folder, id, editing.anchor)
      await backend.chat.prompt(folder, id, crypto.randomUUID(), editing.parts)
    })
    if (result && this.editing === editing) this.editing = null
  }

  async selectBranch(entryId: string): Promise<void> {
    await this.#withSession((folder, id) => backend.chat.selectBranch(folder, id, entryId))
  }

  async fork(entryId: string): Promise<ChatForkInfo | null> {
    const result = await this.#withSession((folder, id) => backend.chat.fork(folder, id, entryId))
    return result?.value ?? null
  }

  release(): void {
    this.#generation++
    this.#closing = false
    this.#ready = false
    this.#handle?.dispose()
    this.#handle = null
    this.#attachId = null
    this.jobOutputs = {}
    this.#watch = null
    this.#watchSeq++
    if (this.#changesTimer !== null) clearTimeout(this.#changesTimer)
    this.#changesTimer = null
    this.#changesSeq++
    this.connection = 'detached'
  }
}

/**
 * Turns that must stay mounted in a windowed transcript: an unmounted review would lose its
 * feedback, and an unmounted question or inline edit would drop its keyboard stops or move focus
 * when recreated.
 */
/** Controller operations resolve to an error message; show it like any other axo failure. */
export function reportFailure(operation: Promise<string | null>): void {
  void operation.then((error) => {
    if (error) notify.error('axo', error)
  })
}

export function interactiveTurnIds(controller: ChatController, turns: Turn[]): string[] {
  const live = controller.state?.live
  const editing = controller.editing?.entryId
  const ids = new Set([...(live?.reviews ?? []), ...(live?.questions ?? [])].map((item) => item.callId))
  if (!editing && !ids.size) return []
  return turns
    .filter(
      (turn) =>
        (editing && turn.user?.id === editing) ||
        turn.steps.some((step) => step.kind === 'tool' && ids.has(step.callId))
    )
    .map((turn) => turn.id)
}
