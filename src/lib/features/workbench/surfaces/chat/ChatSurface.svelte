<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import * as Alert from '$lib/components/ui/alert'
  import { Button, IconButton } from '$lib/components/ui/button'
  import ChatBackground from '$lib/features/backgrounds/ChatBackground.svelte'
  import {
    DEFAULT_BACKGROUND,
    EMPTY_BACKGROUND_LAYOUT_INPUT,
    NONE_BACKGROUND,
    type BackgroundPhase
  } from '$lib/features/backgrounds/sandbox'
  import { resolveBackgroundForChat } from '$lib/features/backgrounds/state.svelte'
  import ChatEmptyStage from './ChatEmptyStage.svelte'
  import ChatFolder from './ChatFolder.svelte'
  import ChatHeader from './ChatHeader.svelte'
  import { retireGreeting } from './greetings'
  import { reportFailure } from '$lib/features/chat/controller.svelte'
  import type { ChatRegistryEntry } from '$lib/features/chat/registry'
  import { getChatRow } from '$lib/features/inbox/state.svelte'
  import { forkAndOpenChat, reopenChat } from '$lib/features/workbench/actions.svelte'
  import { getDraft, getSelectedItem, getSelectionRevision } from '$lib/features/workbench/openItems.svelte'
  import { moveChatFrom, startDraftAt } from '$lib/features/workbench/destination'
  import { openFolder } from '$lib/features/workbench/state.svelte'
  import { saveLastChat } from '$lib/features/workbench/persistence'
  import { getChatModels, holdChatModels, loadChatModels, MODELS_HINT } from '$lib/features/chat/models.svelte'
  import { chatShortcut } from '$lib/features/chat/keymap/bindings.svelte'
  import { ChatKeys, setChatKeys, type KeyScope } from '$lib/features/chat/keymap/router.svelte'
  import { TranscriptNav } from '$lib/features/chat/keymap/nav.svelte'
  import { ASK_ENTRY } from '$lib/features/chat/elements/ask/askDocument'
  import { modelName } from '$lib/features/chat/format'
  import { pendingSetup, turnEndNotice } from '$lib/features/chat/turns'
  import { jobKind, stripRef, transcriptJobs, turnAgentCompletions } from '$lib/features/chat/jobs'
  import { teamKey } from '$lib/features/chat/agentRoster'
  import { openAgentChatTab } from '$lib/features/workbench/rightPane.svelte'
  import { getBoardStore } from '$lib/features/chat/board.svelte'
  import AgentBar from '$lib/features/chat/elements/agent-bar/AgentBar.svelte'
  import type { BlockView } from '$lib/features/chat/view'
  import { Conversation, type ConversationMetrics } from '$lib/features/chat/elements/conversation'
  import { UserBlock, AgentBlock } from '$lib/features/chat/elements/transcript'
  import {
    bandHasEntry,
    groupSteps,
    segmentSteps,
    toolGroupFoldId,
    turnFoldId
  } from '$lib/features/chat/elements/transcript/groupSteps'
  import BackgroundBand from '$lib/features/chat/elements/transcript/BackgroundBand.svelte'
  import RetryRow from '$lib/features/chat/elements/transcript/RetryRow.svelte'
  import {
    isShown,
    loadCaptures,
    reveal,
    revealsIn,
    sessionCaptures,
    type CaptureRun
  } from '$lib/features/memory/captures.svelte'
  import ExtensionDiagnostics from '$lib/features/chat/elements/transcript/ExtensionDiagnostics.svelte'
  import { PromptInput } from '$lib/features/chat/elements/prompt-input'
  import { QueuedMessages } from '$lib/features/chat/elements/queued-messages'
  import { askCountdown } from '$lib/features/chat/elements/ask/askDocument'
  import { fileReference } from '$lib/features/chat/elements/prompt-input/attachments'
  import {
    canonicalSelector,
    mergeModels,
    ModelPicker,
    resolveSelector,
    thinkingLevels,
    type ModelChoice
  } from '$lib/features/chat/elements/model-picker'
  import { ComposerNote } from '$lib/features/chat/elements/composer-note'
  import { backend } from '$lib/api/backend'
  import { hasContent } from '$lib/features/chat/parts/parts'
  import { isImagePart } from '$lib/features/chat/parts/image'
  import { selectFile } from '$lib/features/browser/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { ensureNotes, pickNotes } from '$lib/features/notes/state.svelte'
  import { openRightPanel } from '$lib/features/app-shell/rightPanel.svelte'
  import { toRightPanelView } from '$lib/features/app-shell/sidebar/panelViews'
  import { MessagesSquareIcon, PaperclipIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf } from '$lib/utils/location'

  let {
    entry,
    now,
    compact = false
  }: {
    entry: ChatRegistryEntry
    now: number
    compact?: boolean
  } = $props()

  // The caller keys this surface by chat, so the entry is fixed for its lifetime. Reading the prop
  // reactively throws when closing the chat clears it before this surface is torn down.
  const { controller, view } = untrack(() => entry)
  const folderPath = $derived(controller.folderPath)
  const sessionId = $derived(controller.sessionId)
  const rootSessionId = $derived(compact ? undefined : getSelectedItem()?.rootSessionId)
  const rootId = $derived(rootSessionId ?? sessionId)
  const row = $derived(!compact && rootId ? getChatRow(folderPath, rootId) : undefined)
  const unseenRunId = $derived(row?.unseenRunId ?? null)
  const done = $derived(row?.done)
  const draftKey = $derived(compact ? undefined : getDraft()?.key)
  const selectedKey = $derived(compact ? undefined : getSelectedItem()?.key)
  // The unsent draft this surface shows; the revision fences a draft replaced while its folder is chosen.
  const draftOrigin = $derived.by(() => {
    if (compact) return null
    const key = draftKey
    return key && key === selectedKey ? { key, revision: getSelectionRevision() } : null
  })

  $effect(() => {
    if (!compact && rootId && unseenRunId) {
      void backend.chats
        .seen(hostOf(folderPath), rootId, unseenRunId)
        .catch((error) => notify.error('Could not mark chat seen', getErrorMessage(error)))
    }
  })

  $effect(() => {
    if (!compact && sessionId && controller.hasJournal) saveLastChat({ folderPath, sessionId, rootSessionId })
  })

  // Reattach once per Done transition, even if the close arrives after the list update.
  let retriedDone = false
  $effect(() => {
    if (compact) return
    if (!done) retriedDone = false
    else if (!retriedDone && controller.connection === 'closed') {
      retriedDone = true
      untrack(() => void reconnect())
    }
  })

  const capabilities = $derived(controller.capabilities)
  const canNavigate = $derived(capabilities?.canNavigate ?? true)
  const canSwitchTier = $derived(capabilities?.canSwitchTier ?? true)
  const canSteer = $derived(capabilities?.canSteerMidTurn ?? true)
  const runFork = (entryId: string) => void forkAndOpenChat(controller, entryId)
  function forkAction(isLeaf: boolean): { onFork: ((entryId: string) => void) | undefined; disabledTooltip?: string } {
    if (controller.connection !== 'live') return { onFork: undefined, disabledTooltip: 'Chat is offline' }
    if (controller.readOnly) return { onFork: undefined, disabledTooltip: 'Chat is read-only' }
    if (!((capabilities?.canForkAtEntry ?? true) || (isLeaf && (capabilities?.canForkLeaf ?? true))))
      return { onFork: undefined, disabledTooltip: 'Forking is not supported here' }
    if (!(capabilities?.canForkWhileRunning ?? true) && controller.busy)
      return { onFork: undefined, disabledTooltip: 'Wait for the current response to finish before forking' }
    return { onFork: runFork, disabledTooltip: undefined }
  }
  const entryFork = $derived(forkAction(false))
  const leafFork = $derived(forkAction(true))
  const chat = $derived(controller.state)
  const isChild = $derived(compact || !!chat?.isChild)
  const effectiveRootId = $derived(chat?.rootSessionId ?? rootId)
  const childLabel = $derived(chat?.childMeta?.label ?? 'subagent')
  const blocked = $derived(controller.blocked)
  // Nothing folder-scoped can load for a chat whose folder is gone.
  const folderGone = $derived(blocked?.kind === 'folderMissing')
  $effect(() => controller.holdExtensions())
  $effect(() => {
    if (!folderGone) return holdChatModels(folderPath)
  })
  const models = $derived(getChatModels(folderPath))
  const catalog = $derived(models.catalog)
  const available = $derived(mergeModels(catalog?.models ?? [], chat?.live.availableModels ?? []))
  const { turns, personas } = $derived(controller)
  const jobIndex = $derived(transcriptJobs(turns))
  const completedAgents = $derived(isChild ? null : turnAgentCompletions(turns, jobIndex))
  const captures = $derived(sessionCaptures(folderPath, sessionId).filter(isShown))
  // Compaction captures join their compaction's band; the rest sit after the last turn that started before them.
  const placedCaptures = $derived.by(() => {
    const compactions = new Map<string, string>()
    for (const turn of turns)
      for (const step of turn.steps) if (step.kind === 'compaction') compactions.set(step.id, turn.id)
    const anchored = new Map<string, CaptureRun[]>()
    const after = new Map<string, CaptureRun[]>()
    for (const run of captures) {
      const anchor = run.trigger === 'compaction' && run.anchorEntryId ? compactions.get(run.anchorEntryId) : undefined
      if (anchor) {
        anchored.set(anchor, [...(anchored.get(anchor) ?? []), run])
        continue
      }
      const started = Date.parse(run.startedAt)
      const turn = turns.findLast((turn) => turn.startedAt && Date.parse(turn.startedAt) <= started) ?? turns[0]
      if (turn) after.set(turn.id, [...(after.get(turn.id) ?? []), run])
    }
    return { anchored, after }
  })
  const running = $derived(chat?.live.running ?? false)
  const switching = $derived(chat?.live.maintenance === 'backendSwitch')
  const canStop = $derived(running || !!chat?.live.maintenance)
  const pending = $derived(chat && !chat.isChild ? pendingSetup(turns, chat.live) : [])
  const model = $derived(chat?.live.selected.model ?? null)
  const current = $derived(available.find((item) => item.selector === model))
  const modelUnavailable = $derived(!!model && !!catalog && !current)
  const thinking = $derived(chat?.live.selected.thinking ?? 'off')
  const levels = $derived(thinkingLevels(current, true, chat?.live.availableThinking ?? []))
  // Sends and session commands wait for a connected session that is not in maintenance; the draft never waits.
  const paused = $derived(
    controller.relocating || controller.connection !== 'live' || !!chat?.live.maintenance || !!blocked
  )
  // The model with its effort and tier as one selector, the way the picker reads and writes a choice.
  const selection = $derived(
    model
      ? (canonicalSelector(
          { model, effort: chat?.live.selected.thinking ?? null, tier: chat?.live.selected.serviceTier ?? null },
          available
        ) ?? model)
      : ''
  )
  const modelDisabled = $derived(paused || controller.readOnly || (!available.length && !model))
  const canSend = $derived(!paused && !!model && !modelUnavailable && hasContent(controller.draft))
  const imageWarning = $derived(current?.images === false && controller.draft.some(isImagePart))
  const owner = $derived({ folderPath, sessionId })
  const canBranch = $derived(
    controller.connection === 'live' && !controller.readOnly && !controller.busy && canNavigate
  )
  const editDisabledTooltip = $derived.by(() => {
    if (controller.connection !== 'live') return 'Chat is offline'
    if (controller.readOnly) return 'Chat is read-only'
    if (!canNavigate) return 'Editing is not supported here'
    if (controller.busy) return 'Wait for the current response to finish before editing'
    return undefined
  })
  const root = $derived(!!chat && !chat.isChild)
  const headerPlaceholder = $derived(
    draftOrigin || (root && !controller.hasJournal) ? 'New Chat' : (root && row?.title) || 'Untitled Chat'
  )
  // The composer's folder button: a draft chooses where it starts, a saved chat moves there.
  // The picker opens against whatever asked for it; the shortcut asks on the button's behalf.
  let folderButton = $state<HTMLElement | null>(null)
  const onPath = $derived.by(() => {
    const origin = draftOrigin
    if (origin) return (anchor?: HTMLElement) => startDraftAt(folderPath, origin, anchor ?? folderButton ?? undefined)
    if (!root || !sessionId || !controller.hasJournal) return undefined
    const source = { folderPath, sessionId }
    return (anchor?: HTMLElement) => moveChatFrom(source, anchor ?? folderButton ?? undefined)
  })
  const keywordNames = $derived(root ? (chat?.toolbox.keywords ?? []).map((k) => k.name) : [])
  const keywordMatches = $derived.by(() => {
    if (!root || !sessionId || controller.readOnly) return undefined
    const sid = sessionId
    const folder = folderPath
    return (texts: string[]) => backend.chat.keywordMatches(folder, sid, texts)
  })
  const catalogMessage = $derived(
    models.error
      ? `${models.error} ${MODELS_HINT}`
      : catalog && !available.length
        ? `No axo models are available on this host. ${MODELS_HINT}`
        : null
  )
  const { expansion, overrides } = $derived(view)
  let conversation = $state<Conversation>()
  let composer = $state<PromptInput>()
  const keys = setChatKeys(new ChatKeys())
  const nav = new TranscriptNav(() => composer?.focus())
  let visibleAskIds = $state<string[]>([])
  const pendingAsks = $derived(chat?.live.questions ?? [])
  const orderedAsks = $derived.by(() => {
    if (!pendingAsks.length) return []
    const pending = new Map(pendingAsks.map((ask) => [ask.callId, ask]))
    const ordered = []
    for (const turn of turns) {
      for (const step of turn.steps) {
        if (step.kind !== 'tool' || step.name !== 'ask') continue
        const ask = pending.get(step.callId)
        if (ask) {
          ordered.push(ask)
          pending.delete(step.callId)
        }
      }
    }
    return [...ordered, ...pending.values()]
  })
  const hiddenAsk = $derived(orderedAsks.find((ask) => !visibleAskIds.includes(ask.callId)))
  const questionCount = $derived(
    pendingAsks.reduce((count, ask) => count + ask.blocks.filter((block) => block.type !== 'markdown').length, 0)
  )
  const onAskVisibility = (ids: string[]) => (visibleAskIds = ids)
  const surfaceId = $props.id()
  const backgroundSeed = $derived(sessionId ?? (controller.connection === 'closed' ? (selectedKey ?? surfaceId) : null))
  const resolvedBackground = $derived(isChild ? NONE_BACKGROUND : resolveBackgroundForChat(backgroundSeed))
  const needsBackgroundMetrics = $derived(
    resolvedBackground !== NONE_BACKGROUND && resolvedBackground !== DEFAULT_BACKGROUND
  )
  let conversationMetrics = $state.raw<ConversationMetrics | null>(null)
  const backgroundPhase = $derived.by((): BackgroundPhase => {
    if (pendingAsks.length > 0 || (chat?.live.reviews.length ?? 0) > 0) return 'waiting'
    if (running) return 'working'
    if (turns.length === 0) return 'empty'
    const last = turns.at(-1)
    if (last && turnEndNotice(last)?.kind === 'failed') return 'error'
    return 'idle'
  })
  const backgroundMode = $derived(chat?.live.selected.mode ?? null)
  let modelOpen = $state(false)

  onMount(() => {
    if (controller.connection === 'detached' || (compact && controller.connection === 'closed')) void reconnect()
  })

  $effect(() => {
    if (!folderGone) void ensureNotes(folderPath)
  })

  $effect(() => {
    if (sessionId && !folderGone) void loadCaptures(folderPath, { sessionId, bank: null, limit: 500 })
  })

  async function reconnect() {
    // attach stores the failure for the closed-connection status line.
    await controller.attach().catch(() => {})
  }

  function onSubmit() {
    if (!canSend) return
    if (draftOrigin) retireGreeting()
    const sending = controller.send()
    conversation?.scrollToBottom()
    return sending.then(() => conversation?.scrollToBottom())
  }

  function configure(name: string, args: Record<string, unknown>) {
    reportFailure(controller.runCommand(name, args))
  }

  async function stop() {
    try {
      await controller.stop()
    } catch (error) {
      notify.error('Stop chat failed', getErrorMessage(error))
    }
  }

  /** The picker's choice as session commands: another model takes its options along, the same one changes only them. */
  function chooseModel(choice: ModelChoice) {
    const picked = resolveSelector(choice.selector, available)?.parts
    if (!picked) return
    const effort = choice.effort ?? picked.effort
    const tier = choice.tier ?? picked.tier
    if (picked.model && picked.model !== model) {
      const selector = canonicalSelector({ model: picked.model, effort, tier }, available, choice.selector)
      return configure('model', { model: selector ?? picked.model })
    }
    if (effort && effort !== thinking) configure('thinking', { level: effort })
    if (tier && tier !== chat?.live.selected.serviceTier) configure('tier', { tier })
  }

  // `@` covers project files; the paperclip browses the whole machine the chat runs on.
  async function attachFile(anchor: HTMLElement) {
    const picked = await selectFile({ path: folderPath, anchor })
    if (picked) composer?.insertPart({ type: 'file', path: fileReference(picked.path, folderPath, picked.folder) })
  }

  function onOpenMemory() {
    openRightPanel(toRightPanelView('memory'))
  }

  function onOpenJob(ref?: string) {
    if (!ref || jobKind(ref) === 'command') {
      if (ref) view.selectedJob = ref
      openRightPanel(toRightPanelView('jobs'))
      return
    }
    const cleanRef = stripRef(ref)
    if (effectiveRootId) {
      const store = getBoardStore(folderPath, effectiveRootId)
      if (jobKind(cleanRef) === 'team' && store) {
        for (const participant of store.participants.values()) {
          if (participant.team?.teamId === cleanRef) {
            view.boardFilter = teamKey(participant.team)
            openRightPanel(toRightPanelView('agents'))
            return
          }
        }
      }
      const job = (chat?.live.jobs ?? []).find(
        (j) =>
          j.id === cleanRef ||
          (j.kind.kind === 'child' && (j.kind.team?.id === cleanRef || j.kind.team?.member === cleanRef))
      )
      let participant = undefined
      if (store) {
        for (const p of store.participants.values()) {
          if (p.jobId === cleanRef || p.label === cleanRef || p.team?.member === cleanRef) {
            participant = p
            break
          }
        }
      }
      const targetSessionId = (job?.kind.kind === 'child' ? job.kind.sessionId : null) ?? participant?.sessionId ?? null
      const targetLabel =
        participant?.label ?? (job?.kind.kind === 'child' ? (job.kind.team?.member ?? job.id) : cleanRef)
      if (targetSessionId) {
        openAgentChatTab(folderPath, targetSessionId, effectiveRootId, targetLabel)
        return
      }
    }
    openRightPanel(toRightPanelView('agents'))
  }

  function onOpenBoard() {
    openRightPanel(toRightPanelView('agents'))
  }

  $effect(() => {
    const request = view.jump
    if (!request) return
    view.jump = null
    untrack(() => void revealStep(request.stepId))
  })

  // Review of one of this chat's captures: open its band and scroll to it. A request that can't resolve to a band
  // yet (turns or captures still loading) stays pending until it can.
  $effect(() => {
    const captureId = revealsIn(folderPath, sessionId)
    const run = captureId === null ? undefined : captures.find((run) => run.id === captureId)
    const band = run && bandOf(run)
    if (!band) return
    reveal.current = null
    overrides[band.id] = 'preview'
    void tick().then(() => conversation?.jumpToView(band.turnId, band.id))
  })

  /** Locate the owning turn even when the capture band isn't mounted. */
  function bandOf(run: CaptureRun) {
    for (const [turnId, runs] of placedCaptures.after)
      if (runs.includes(run)) return { turnId, id: 'band:after:' + turnId }
    for (const turn of turns)
      for (const step of groupSteps(turn.steps))
        if (step.kind === 'band' && run.anchorEntryId !== null && bandHasEntry(step, run.anchorEntryId))
          return { turnId: turn.id, id: step.id }
    return null
  }

  /** Open the turn's work, the step and the tool group holding a step, then scroll to it. */
  async function revealStep(stepId: string) {
    for (const turn of turns) {
      for (const segment of segmentSteps(groupSteps(turn.steps), () => jobIndex)) {
        if (segment.kind !== 'work') continue
        for (const step of segment.steps) {
          const group = step.kind === 'toolGroup' && step.calls.some((call) => call.id === stepId) ? step : null
          if (step.id !== stepId && !group) continue
          overrides[turnFoldId(turn.id)] = 'preview'
          overrides[segment.id] = 'preview'
          if (group) overrides[toolGroupFoldId(group)] = 'preview'
          overrides[stepId] = 'preview'
          await tick()
          conversation?.jumpToView(turn.id, stepId)
          return
        }
      }
    }
  }

  function onView(stepId: string, next: BlockView) {
    const change = () => {
      overrides[stepId] = next
    }
    if (conversation) void conversation.preserveScroll(change, stepId)
    else change()
  }

  /** Moves the keyboard to an ask's first open question. */
  function enterAsk(callId: string) {
    nav.enter(`[data-ask-call-id="${CSS.escape(callId)}"]`, ASK_ENTRY)
  }

  // Commands that work anywhere in the chat view; inner scopes (composer, transcript) go first.
  const surface: KeyScope = {
    commands: {
      cycleThinking: () => {
        if (paused || controller.readOnly || !model || !levels.length || capabilities?.canSwitchThinking === false)
          return false
        configure('thinking', { level: levels[(levels.indexOf(thinking) + 1) % levels.length] })
      },
      pickModel: () => {
        if (modelDisabled) return false
        modelOpen = true
      },
      cycleDetails: (event) => {
        if (event.repeat) return
        const change = () => {
          view.expansion = expansion === 'collapsed' ? 'preview' : expansion === 'preview' ? 'full' : 'collapsed'
          view.overrides = {}
        }
        if (conversation) void conversation.preserveScroll(change)
        else change()
      },
      jumpToQuestion: (event) => {
        const ask = hiddenAsk ?? orderedAsks[0]
        if (!ask) return false
        if (!event.repeat) enterAsk(ask.callId)
      },
      moveChat: (event) => {
        if (!onPath) return false
        if (!event.repeat) onPath()
      },
      enterTranscript: () => nav.enter(),
      pageUp: () => conversation?.scrollPage(-1),
      pageDown: () => conversation?.scrollPage(1)
    },
    type: (key) => {
      if (!composer) return false
      composer.focus(key)
    }
  }
</script>

<!-- The chat view's one keyboard listener (ChatKeys); scopes inside register their own commands. -->
<div
  data-slot="chat-surface"
  role="region"
  aria-label="Axo agent"
  tabindex="-1"
  {@attach keys.listen}
  {@attach keys.scope(() => surface)}
  class="relative flex min-h-0 flex-1 flex-col bg-ground"
>
  <div class="relative flex min-h-0 flex-1 flex-row overflow-clip">
    <!-- isolate scopes the background's negative z-index so it paints above this bg but under the transcript. -->
    <div class="relative isolate flex min-h-0 min-w-0 flex-1 flex-col">
      {#if !isChild}
        <ChatBackground
          background={resolvedBackground}
          active={turns.length > 0}
          working={running}
          phase={backgroundPhase}
          turnCount={turns.length}
          scrolled={conversationMetrics?.scrolled ?? false}
          mode={backgroundMode}
          layout={conversationMetrics ?? EMPTY_BACKGROUND_LAYOUT_INPUT}
        />
      {/if}
      <ExtensionDiagnostics {controller} />
      <Conversation
        bind:this={conversation}
        {nav}
        {turns}
        {controller}
        {onAskVisibility}
        onMetrics={needsBackgroundMetrics ? (metrics) => (conversationMetrics = metrics) : undefined}
        scrollState={view.scroll}
        rowMemory={view.rows}
      >
        {#snippet header()}
          {#if compact}
            {@const childTeam = chat?.childMeta?.team}
            {@const childAgent = chat?.childMeta?.agent}
            <header data-slot="agent-chat-header" class="flex h-9 min-w-0 items-center gap-2">
              <span class="flex size-7 shrink-0 items-center justify-center">
                <Icon icon={MessagesSquareIcon} size={14} class="text-accent" />
              </span>
              <span class="truncate text-base font-medium text-bright">{childLabel}</span>
              {#if childTeam}
                <span class="shrink-0 font-mono text-xs text-muted">#{childTeam.name || childTeam.id}</span>
              {/if}
              {#if childAgent}
                <span class="shrink-0 text-xs text-muted">{childAgent}</span>
              {/if}
              {#if model}
                <span class="truncate font-mono text-2xs text-subtle">· {modelName(model)}</span>
              {/if}
            </header>
          {:else}
            <ChatHeader
              {controller}
              placeholder={headerPlaceholder}
              locked={!!draftOrigin ||
                !controller.hasJournal ||
                controller.connection !== 'live' ||
                controller.readOnly}
            />
          {/if}
        {/snippet}
        {#if draftOrigin}
          <ChatEmptyStage
            {folderPath}
            ready={chat !== null || controller.connection === 'closed'}
            {personas}
            selectedAgent={chat?.live.selected.agent ?? null}
            personaDisabled={controller.connection !== 'live' || controller.readOnly}
            onSelectPersona={(agent) => reportFailure(controller.setAgent(agent))}
            onSelectMachine={(target) => void openFolder(target, { origin: draftOrigin })}
            {catalogMessage}
          />
        {/if}
        {#snippet row(turn, turnIndex)}
          {#if turn.user}
            {@const isPending = turn.user.id.startsWith('pending:')}
            <UserBlock
              entry={turn.user}
              {controller}
              canBranch={canBranch && !isPending}
              editDisabledTooltip={isPending ? 'Sending message…' : editDisabledTooltip}
              onFork={isPending ? undefined : entryFork.onFork}
              forkDisabledTooltip={isPending ? 'Sending message…' : entryFork.disabledTooltip}
              {owner}
              commands={chat?.commands ?? []}
              models={available}
            />
          {/if}
          {#if turn.steps.length || turn.running || turn.end}
            {@const fork = turnIndex === turns.length - 1 ? leafFork : entryFork}
            <AgentBlock
              {turn}
              {turns}
              jobs={jobIndex}
              {turnIndex}
              {controller}
              {folderPath}
              {sessionId}
              rootSessionId={effectiveRootId}
              completedAgents={completedAgents?.get(turn.id) ?? []}
              onFork={fork.onFork}
              forkDisabledTooltip={fork.disabledTooltip}
              {now}
              {expansion}
              {overrides}
              {onView}
              {onOpenJob}
              onOpenBoard={!isChild ? onOpenBoard : undefined}
              onOpenPlan={() => openRightPanel(toRightPanelView('plan'))}
              captures={placedCaptures.anchored.get(turn.id) ?? []}
              {onOpenMemory}
            />
          {/if}
          {#if placedCaptures.after.has(turn.id)}
            {@const id = `band:after:${turn.id}`}
            <BackgroundBand
              {id}
              captures={placedCaptures.after.get(turn.id)}
              view={overrides[id] ?? (expansion === 'full' ? 'preview' : 'collapsed')}
              {onView}
              {folderPath}
              {sessionId}
              {onOpenMemory}
            />
          {/if}
        {/snippet}
        {#snippet tail()}
          {#if chat && !turns.length && chat.live.maintenance}
            <BackgroundBand
              id="band:live"
              maintenance={chat.live.maintenance}
              contextTokens={chat.live.stats.contextTokens}
              view={overrides['band:live'] ?? 'collapsed'}
              {onView}
              {folderPath}
              {sessionId}
            />
          {/if}
          {#if chat && chat.live.maintenance !== null && chat.live.retry && !(turns.at(-1)?.running ?? false)}
            <RetryRow retry={chat.live.retry} class="py-2" />
          {/if}
        {/snippet}
        {#snippet footer()}
          {#if controller.connection === 'closed'}
            <Alert.Root variant="danger" class="flex items-center justify-between gap-3">
              <Alert.Description>{controller.error ?? 'The axo connection closed.'}</Alert.Description>
              <Button size="xs" onclick={() => void reconnect()}>Reconnect</Button>
            </Alert.Root>
          {:else if controller.readOnly && chat?.isChild}
            <div
              class="flex items-center justify-center gap-2 rounded-lg border border-edge bg-surface px-3 py-2 text-xs text-muted"
            >
              <span>Saved subagent transcript</span>
              {#if controller.connection === 'live'}
                <Button variant="outline" size="xs" onclick={() => void controller.resume()}>Resume</Button>
              {/if}
            </div>
          {:else}
            {#if blocked?.kind === 'folderMissing'}
              <ComposerNote tone="danger">
                This chat's folder is gone. Move it to keep working.
                {#snippet action()}
                  <Button
                    variant="outline"
                    size="xs"
                    disabled={!onPath}
                    onclick={(event) => onPath?.(event.currentTarget)}>Move…</Button
                  >
                {/snippet}
              </ComposerNote>
            {:else if blocked?.kind === 'openFailed'}
              <ComposerNote tone="danger">
                <span class="min-w-0 truncate" title={blocked.message}>Can't continue this chat: {blocked.message}</span
                >
                {#snippet action()}
                  <Button variant="outline" size="xs" onclick={() => void reconnect()}>Retry</Button>
                {/snippet}
              </ComposerNote>
            {:else if controller.readOnly && sessionId}
              <ComposerNote>
                Done. Send a message to reopen it.
                {#snippet action()}
                  <Button
                    variant="outline"
                    size="xs"
                    disabled={paused}
                    onclick={() => void reopenChat(folderPath, sessionId!)}>Reopen</Button
                  >
                {/snippet}
              </ComposerNote>
            {:else}
              <QueuedMessages {controller} {owner} onEdited={() => composer?.focus()} />
            {/if}
            {#if hiddenAsk}
              {@const callId = hiddenAsk.callId}
              <ComposerNote tone="waiting">
                <span class="font-medium text-fg">axo is waiting on {questionCount} questions</span>
                {#if hiddenAsk.deadlineMs !== null}
                  <span class="min-w-0 truncate"
                    >suggested answers apply in <span class="tabular-nums"
                      >{askCountdown(hiddenAsk.deadlineMs, now)}</span
                    ></span
                  >
                {/if}
                {#snippet action()}
                  <Button variant="accent" size="xs" onclick={() => enterAsk(callId)}>Jump to questions</Button>
                {/snippet}
              </ComposerNote>
            {/if}
            {#if pending.length && !blocked}
              {#snippet revert()}
                <Button
                  variant="ghost"
                  size="xs"
                  disabled={controller.connection !== 'live'}
                  onclick={() => reportFailure(controller.revertSetup(pending))}>Cancel</Button
                >
              {/snippet}
              <ComposerNote action={revert}>
                <span>{turns.at(-1)?.running ? 'Next step' : 'Next message'}:</span>
                <span class="min-w-0 truncate text-fg"
                  >{pending
                    .map(({ key, to }) =>
                      key === 'persona'
                        ? (to ?? 'Default')
                        : key === 'mode'
                          ? (to ?? 'no mode')
                          : key === 'model'
                            ? modelName(to ?? '')
                            : key === 'tier'
                              ? `${to} tier`
                              : `${to} effort`
                    )
                    .join(' · ')}</span
                >
              </ComposerNote>
            {/if}
            {#if models.error && turns.length && !folderGone}
              <ComposerNote tone="danger">
                <span class="min-w-0 truncate">Models didn't load: {models.error}</span>
                {#snippet action()}
                  <Button variant="ghost" size="xs" onclick={() => void loadChatModels(folderPath)}>Retry</Button>
                {/snippet}
              </ComposerNote>
            {/if}
            {#if !isChild && effectiveRootId}
              <AgentBar
                {controller}
                {folderPath}
                rootSessionId={effectiveRootId}
                {now}
                bind:expanded={view.agentBarExpanded}
                {onOpenBoard}
              />
            {/if}
            <PromptInput
              bind:this={composer}
              bind:parts={controller.draft}
              textView
              notes={(query) => pickNotes(folderPath, query)}
              {owner}
              models={available}
              extensions={controller.extensions}
              {running}
              {canSteer}
              onCommand={(name, args) => controller.runCommand(name, args)}
              onMode={(name, parts) => controller.setMode(name, parts)}
              keywords={keywordNames}
              {keywordMatches}
              onStop={canStop ? () => void stop() : undefined}
              onLeaveUp={() => nav.enter()}
              {paused}
              blocked={blocked
                ? null
                : modelUnavailable
                  ? `${model} is no longer available. Pick another model to continue.`
                  : chat && !model
                    ? 'Pick a model to start.'
                    : null}
              placeholder={switching
                ? 'Switching backend…'
                : pendingAsks.length
                  ? 'Or reply here to steer instead…'
                  : running
                    ? canSteer
                      ? 'Steer axo…'
                      : 'Queue follow-up…'
                    : 'Ask axo…'}
              hints={!running && !pendingAsks.length}
              commands={isChild ? [] : (chat?.commands ?? [])}
              {onSubmit}
              onFollowUp={() => {
                if (canSend) return controller.followUp().then(() => conversation?.scrollToBottom())
              }}
            >
              {#snippet start()}
                <IconButton
                  ariaLabel="Attach File"
                  size="md"
                  onclick={(event) =>
                    event.currentTarget instanceof HTMLElement && void attachFile(event.currentTarget)}
                >
                  <Icon icon={PaperclipIcon} size={14} />
                </IconButton>
                {#if !isChild}
                  <ChatFolder
                    {folderPath}
                    gone={folderGone}
                    draft={!!draftOrigin}
                    onPick={onPath}
                    bind:ref={folderButton}
                  />
                {/if}
              {/snippet}
              {#snippet end()}
                <ModelPicker
                  variant="ghost"
                  label={chatShortcut('pickModel') ? `Model (${chatShortcut('pickModel')})` : 'Model'}
                  value={selection}
                  models={available}
                  loaded={!!catalog}
                  roles={catalog?.roles ?? []}
                  switchTier={catalog?.keepsServiceTier ? 'keep' : 'reset'}
                  effectiveTier={chat?.live.selected.appliedServiceTier ?? undefined}
                  currentBackend={controller.backend}
                  hasHistory={controller.hasJournal}
                  {canSwitchTier}
                  availableThinking={chat?.live.availableThinking}
                  shortcutHint={chatShortcut('cycleThinking')}
                  side="top"
                  align="end"
                  bind:open={modelOpen}
                  disabled={modelDisabled}
                  onSelect={chooseModel}
                >
                  {#snippet note()}
                    <p class="text-xs text-muted">
                      Applies from the next request.{#if canSwitchTier}
                        Also <span class="font-mono">/tier fast</span>.{/if}
                    </p>
                  {/snippet}
                </ModelPicker>
              {/snippet}
            </PromptInput>
            {#if imageWarning}
              <p role="status" class="mt-1 px-2 text-sm text-warning">The selected model does not accept images.</p>
            {/if}
          {/if}
        {/snippet}
      </Conversation>
    </div>
  </div>
</div>
