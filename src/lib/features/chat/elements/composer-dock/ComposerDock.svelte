<!--
  @component
  ComposerDock — unified hairline-divided cap mounted directly inside PromptInput's top slot.
  Combines priority notices (blocked, read-only, auto-paused, off-screen ask, pending setup,
  model catalog errors) with a clean chevron-free Tab Strip and mutually exclusive upward
  drawers for live subagents (with Open Board inside the drawer header) and queued messages.
-->

<script lang="ts">
  import { tick, type Snippet } from 'svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import { buildAgentRoster, groupAgentTeams, stopAgentJob, type AgentRosterItem } from '$lib/features/chat/agentRoster'
  import { boardUnreadCount, getBoardStore, retainBoard } from '$lib/features/chat/board.svelte'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import AgentRosterRow from '$lib/features/chat/elements/AgentRosterRow.svelte'
  import { formatCount, formatDuration, modelName, plainFirstLine } from '$lib/features/chat/format'
  import { isActiveJob } from '$lib/features/chat/jobs'
  import PartChip from '$lib/features/chat/parts/PartChip.svelte'
  import { partsText } from '$lib/features/chat/parts/parts'
  import type { SetupChange } from '$lib/features/chat/turns'
  import type { ComposerDockTab } from '$lib/features/chat/viewState.svelte'
  import { openAgentChatTab } from '$lib/features/workbench/rightPane.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatBoardMessage, ChatQueued } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import {
    ArrowRight02Icon,
    ArrowUpRight01Icon,
    Delete02Icon,
    HashIcon,
    Navigation03Icon,
    PencilEdit02Icon,
    Queue01Icon
  } from '@hugeicons/core-free-icons'

  export type ComposerBlocked = { kind: 'folderMissing' } | { kind: 'openFailed'; message: string } | null

  export type HiddenAskNotice = {
    callId: string
    questionCount: number
    countdown: string | null
  } | null

  let {
    controller,
    owner,
    rootSessionId = null,
    now,
    activeTab = $bindable<ComposerDockTab>(null),
    blocked = null,
    readOnly = false,
    paused = false,
    canMoveFolder = false,
    hiddenAsk = null,
    pendingSetup = [],
    modelsError = null,
    onMoveFolder,
    onReconnect,
    onReopen,
    onJumpAsk,
    onCancelSetup,
    onRetryModels,
    onOpenBoard,
    onEdited
  }: {
    controller: ChatController
    owner: { folderPath: string; sessionId: string | null }
    rootSessionId?: string | null
    now: number
    activeTab?: ComposerDockTab
    blocked?: ComposerBlocked
    readOnly?: boolean
    paused?: boolean
    canMoveFolder?: boolean
    hiddenAsk?: HiddenAskNotice
    pendingSetup?: SetupChange[]
    modelsError?: string | null
    onMoveFolder?: (anchor: HTMLElement) => void
    onReconnect?: () => void
    onReopen?: () => void
    onJumpAsk?: (callId: string) => void
    onCancelSetup?: () => void
    onRetryModels?: () => void
    onOpenBoard?: () => void
    onEdited?: () => void
  } = $props()

  // Stay subscribed even while hidden so BoardStore stays warm for TurnAgentsCard and unread badges.
  $effect(() => {
    const id = rootSessionId
    if (!id) return
    return retainBoard(owner.folderPath, id)
  })

  const live = $derived(controller.state?.live)
  const queue = $derived(blocked || readOnly ? [] : (live?.queue ?? []))
  const running = $derived(live?.running ?? false)
  const autoPaused = $derived(!blocked && !readOnly && (live?.autoPaused ?? false))
  const liveJobs = $derived(live?.jobs ?? [])
  const runningJobs = $derived(liveJobs.filter((job) => isActiveJob(job.status)).length)
  const waitingResults = $derived(liveJobs.reduce((sum, job) => sum + job.pendingResults, 0))
  // ponytail: held teammate mail and quiet host messages are not counted; axo does not expose them per session.
  const showAutoPaused = $derived(autoPaused && (queue.length > 0 || runningJobs > 0 || waitingResults > 0))
  const disabled = $derived(controller.connection !== 'live')
  const held = $derived(autoPaused && !running)

  const store = $derived(rootSessionId ? getBoardStore(owner.folderPath, rootSessionId) : null)
  const unread = $derived(store ? boardUnreadCount(store) : 0)

  const latestResultBySession = $derived.by(() => {
    const map = new Map<string, string>()
    if (!store) return map
    for (const msg of store.messages) {
      if (msg.kind === 'result' && msg.from.kind === 'agent') {
        map.set(msg.from.sessionId, plainFirstLine(msg.text))
      }
    }
    return map
  })

  const allAgents = $derived(
    rootSessionId
      ? buildAgentRoster({
          rootSessionId,
          participants: store?.participants,
          liveJobs,
          latestResults: latestResultBySession,
          idleLabel: 'done'
        })
      : []
  )
  const activeTeams = $derived(groupAgentTeams(allAgents, store?.messages).filter((team) => team.activeCount > 0))
  const activeSoloAgents = $derived(allAgents.filter((row) => !row.team && row.status === 'active'))
  const activeAgentCount = $derived(allAgents.filter((row) => row.status === 'active').length)
  const soleTeam = $derived(activeTeams.length === 1 && activeSoloAgents.length === 0 ? activeTeams[0] : null)
  const earliestActiveStart = $derived.by(() => {
    let min: number | null = null
    for (const row of allAgents) {
      if (row.startedAt !== null && (min === null || row.startedAt < min)) min = row.startedAt
    }
    return min
  })
  const canKill = $derived(controller.connection === 'live' && !controller.readOnly)

  const hasSteer = $derived(queue.some((item) => item.kind === 'steer'))
  const hasFollowUp = $derived(queue.some((item) => item.kind === 'followUp'))
  const queueSummary = $derived(
    held
      ? 'Held until resumed or new input arrives'
      : running
        ? hasSteer && hasFollowUp
          ? 'Steers cut in next · follow-ups wait'
          : hasSteer
            ? 'Steers cut in next'
            : 'Sends when turn finishes'
        : 'Sending next'
  )

  let busyId = $state<string | null>(null)

  const effectiveTab = $derived<ComposerDockTab>(
    activeTab === 'agents' && activeAgentCount > 0
      ? 'agents'
      : activeTab === 'queue' && queue.length > 0
        ? 'queue'
        : null
  )

  /** Auto-open the Queued drawer when the user queues a message unless Agents is currently shown. */
  export function openQueue(): void {
    if (effectiveTab !== 'agents') activeTab = 'queue'
  }

  const showStrip = $derived(activeAgentCount > 0 || queue.length > 0)
  const hasAny = $derived(
    !!blocked ||
      (readOnly && !!owner.sessionId) ||
      showAutoPaused ||
      !!hiddenAsk ||
      (pendingSetup.length > 0 && !blocked) ||
      !!modelsError ||
      showStrip
  )

  async function act(submissionId: string, operation: () => Promise<void>) {
    if (disabled || busyId !== null) return
    busyId = submissionId
    try {
      await operation()
    } finally {
      busyId = null
    }
  }

  function sendTooltip(item: ChatQueued): string {
    if (held) return item.kind === 'followUp' ? 'Promote and resume now' : 'Resume and send held messages'
    return item.kind === 'followUp' ? 'Promote to steer' : 'Interrupt turn and send now'
  }

  function openAgent(row: AgentRosterItem) {
    if (!rootSessionId) return
    openAgentChatTab(owner.folderPath, row.sessionId, rootSessionId, row.label)
  }

  function msgSender(msg: ChatBoardMessage): string {
    return msg.from.kind === 'user' ? 'you' : msg.from.label
  }

  function formatSetup(items: SetupChange[]): string {
    return items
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
      .join(' · ')
  }
</script>

{#snippet noticeRow(body: Snippet, action: Snippet, options?: { warning?: boolean; dot?: 'danger' | 'waiting' })}
  <div
    class={cn(
      'flex min-h-8 min-w-0 items-center gap-2 py-1 ps-3 pe-1.5 text-xs',
      options?.warning ? 'bg-warning-bg text-fg' : 'text-muted'
    )}
  >
    {#if options?.dot}<StatusDot tone={options.dot} size="sm" />{/if}
    {@render body()}
    {@render action()}
  </div>
{/snippet}

{#if hasAny}
  <div
    data-slot="composer-dock"
    class="divide-y divide-edge/80 overflow-hidden rounded-t-[11px] border-b border-edge bg-surface"
  >
    {#if blocked?.kind === 'folderMissing'}
      {#snippet folderMissingBody()}
        <span class="min-w-0 flex-1 truncate">This chat's folder is gone. Move it to keep working.</span>
      {/snippet}
      {#snippet folderMissingAction()}
        <Button
          variant="outline"
          size="xs"
          disabled={!canMoveFolder}
          onclick={(event) => onMoveFolder?.(event.currentTarget)}>Move…</Button
        >
      {/snippet}
      {@render noticeRow(folderMissingBody, folderMissingAction, { dot: 'danger' })}
    {:else if blocked?.kind === 'openFailed'}
      {@const message = blocked.message}
      {#snippet openFailedBody()}
        <span class="min-w-0 flex-1 truncate" title={message}>Can't continue this chat: {message}</span>
      {/snippet}
      {#snippet openFailedAction()}
        <Button variant="outline" size="xs" onclick={() => onReconnect?.()}>Retry</Button>
      {/snippet}
      {@render noticeRow(openFailedBody, openFailedAction, { dot: 'danger' })}
    {:else if readOnly && owner.sessionId}
      {#snippet readOnlyBody()}
        <span class="min-w-0 flex-1 truncate">Done. Send a message to reopen it.</span>
      {/snippet}
      {#snippet readOnlyAction()}
        <Button variant="outline" size="xs" disabled={paused} onclick={() => onReopen?.()}>Reopen</Button>
      {/snippet}
      {@render noticeRow(readOnlyBody, readOnlyAction)}
    {/if}

    {#if showAutoPaused}
      {#snippet autoPausedBody()}
        <span class="min-w-0 flex-1 truncate">
          {queue.length
            ? 'Paused after a stop or error. Queued messages wait until resumed.'
            : waitingResults > 0
              ? `${formatCount(waitingResults, 'background result')} finished while paused.`
              : `${formatCount(runningJobs, 'background job')} still running while paused.`}
        </span>
      {/snippet}
      {#snippet autoPausedAction()}
        <Button variant="outline" size="xs" onclick={() => void controller.resumeWakes()}>Resume</Button>
      {/snippet}
      {@render noticeRow(autoPausedBody, autoPausedAction, { warning: true, dot: 'waiting' })}
    {/if}

    {#if hiddenAsk}
      {@const askCallId = hiddenAsk.callId}
      {@const askQuestionCount = hiddenAsk.questionCount}
      {@const askCountdown = hiddenAsk.countdown}
      {#snippet hiddenAskBody()}
        <span class="shrink-0 font-medium">axo is waiting on {askQuestionCount} questions</span>
        {#if askCountdown}
          <span class="min-w-0 truncate text-muted"
            >auto-applies in <span class="tabular-nums">{askCountdown}</span></span
          >
        {/if}
      {/snippet}
      {#snippet hiddenAskAction()}
        <Button variant="accent" size="xs" class="ms-auto shrink-0" onclick={() => onJumpAsk?.(askCallId)}>Jump</Button>
      {/snippet}
      {@render noticeRow(hiddenAskBody, hiddenAskAction, { warning: true, dot: 'waiting' })}
    {/if}

    {#if pendingSetup.length && !blocked}
      {#snippet pendingSetupBody()}
        <span class="shrink-0">{running ? 'Next step' : 'Next message'}:</span>
        <span class="min-w-0 flex-1 truncate text-fg">{formatSetup(pendingSetup)}</span>
      {/snippet}
      {#snippet pendingSetupAction()}
        <Button variant="ghost" size="xs" {disabled} onclick={() => onCancelSetup?.()}>Cancel</Button>
      {/snippet}
      {@render noticeRow(pendingSetupBody, pendingSetupAction)}
    {/if}

    {#if modelsError}
      {#snippet modelsErrorBody()}
        <span class="min-w-0 flex-1 truncate">Models didn't load: {modelsError}</span>
      {/snippet}
      {#snippet modelsErrorAction()}
        <Button variant="ghost" size="xs" onclick={() => onRetryModels?.()}>Retry</Button>
      {/snippet}
      {@render noticeRow(modelsErrorBody, modelsErrorAction, { dot: 'danger' })}
    {/if}

    {#if effectiveTab === 'agents'}
      <div data-slot="dock-drawer-agents" class="bg-raised/45">
        <div class="flex items-center justify-between gap-2 border-b border-edge/60 px-3 py-1.5 text-xs">
          <div class="flex min-w-0 items-center gap-1.5 font-mono">
            {#if soleTeam}
              <Icon icon={HashIcon} size={11} class="shrink-0 text-accent" />
              <span class="truncate font-semibold text-bright">{soleTeam.name}</span>
              <span class="shrink-0 text-accent tabular-nums"
                >{soleTeam.activeCount}/{soleTeam.members.length} live</span
              >
            {:else}
              <span class="font-semibold text-bright tabular-nums">{formatCount(activeAgentCount, 'agent')}</span>
              <span class="text-accent">live</span>
            {/if}
            {#if earliestActiveStart !== null}
              <span class="text-subtle">·</span>
              <span class="text-muted tabular-nums">{formatDuration(Math.max(0, now - earliestActiveStart))}</span>
            {/if}
          </div>
          {#if onOpenBoard}
            <Button
              variant="ghost"
              size="xs"
              class="h-5.5 shrink-0 gap-1 px-1.5 font-mono text-2xs text-accent hover:text-bright"
              onclick={onOpenBoard}
            >
              <span>Open Board</span>
              {#if unread > 0}
                <span
                  class="rounded-full bg-accent px-1 font-mono text-2xs leading-tight font-semibold text-on-accent tabular-nums"
                >
                  {unread > 99 ? '99+' : unread}
                </span>
              {/if}
              <Icon icon={ArrowUpRight01Icon} size={11} />
            </Button>
          {/if}
        </div>
        <div class="max-h-56 overflow-y-auto py-1">
          {#each activeTeams as team, idx (team.key)}
            <div class={idx > 0 ? 'mt-1 border-t border-edge/60 pt-1' : ''}>
              {#if activeTeams.length > 1 || activeSoloAgents.length > 0}
                <div class="flex items-center gap-1.5 px-2.5 py-1 text-2xs">
                  <Icon icon={HashIcon} size={11} class="shrink-0 text-accent" />
                  <span class="font-mono font-semibold text-bright">{team.name}</span>
                  <span class="font-mono text-muted tabular-nums">{team.activeCount}/{team.members.length} live</span>
                  {#if team.msgCount > 0}
                    <span class="text-subtle">·</span>
                    <span class="font-mono text-subtle tabular-nums">{formatCount(team.msgCount, 'msg')}</span>
                  {/if}
                </div>
              {/if}
              {#if team.latestMessage}
                <div class="mx-2.5 mb-1 truncate rounded bg-surface/80 px-2 py-0.5 text-2xs text-muted">
                  <span class="font-mono text-fg">{msgSender(team.latestMessage)}:</span>
                  {plainFirstLine(team.latestMessage.text)}
                </div>
              {/if}
              <div class="relative">
                <div class="pointer-events-none absolute top-0 bottom-0 left-3 w-px bg-edge"></div>
                {#each team.members as member (member.sessionId)}
                  <AgentRosterRow
                    agent={member}
                    {now}
                    {canKill}
                    indented
                    onOpen={() => openAgent(member)}
                    onStop={(e) => {
                      e.stopPropagation()
                      void stopAgentJob(controller, member.jobId)
                    }}
                  />
                {/each}
              </div>
            </div>
          {/each}

          {#if activeSoloAgents.length > 0}
            {#if activeTeams.length > 0}
              <div
                class="mt-1 border-t border-edge/60 px-2.5 pt-1.5 pb-0.5 font-mono text-2xs font-medium tracking-wider text-subtle uppercase"
              >
                Solo agents
              </div>
            {/if}
            {#each activeSoloAgents as agent (agent.sessionId)}
              <AgentRosterRow
                {agent}
                {now}
                {canKill}
                onOpen={() => openAgent(agent)}
                onStop={(e) => {
                  e.stopPropagation()
                  void stopAgentJob(controller, agent.jobId)
                }}
              />
            {/each}
          {/if}
        </div>
      </div>
    {:else if effectiveTab === 'queue'}
      <div data-slot="dock-drawer-queue" class="bg-raised/45">
        <div class="flex items-center justify-between gap-2 border-b border-edge/60 px-3 py-1.5 text-xs">
          <span class="font-mono font-semibold text-bright">Queued messages</span>
          <span class={cn('truncate text-2xs', held ? 'text-warning' : 'text-muted')}>{queueSummary}</span>
        </div>
        <ul class="max-h-48 divide-y divide-edge/60 overflow-y-auto">
          {#each queue as item (item.submissionId)}
            {@const rowBusy = disabled || busyId === item.submissionId}
            <li class="flex items-start gap-2 px-3 py-1.5">
              <span
                class={cn(
                  'mt-0.5 inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 text-2xs font-medium',
                  held
                    ? 'border-warning/35 bg-warning-bg text-warning-bright'
                    : item.kind === 'steer'
                      ? 'border-accent/35 bg-accent-bg text-accent-bright'
                      : 'border-edge bg-raised text-muted'
                )}
              >
                <Icon icon={item.kind === 'steer' ? Navigation03Icon : Queue01Icon} size={11} />
                {item.kind === 'steer' ? 'Steer' : 'Follow-up'}
              </span>

              <div
                class="flex min-w-0 flex-1 flex-wrap items-center gap-1 pt-0.5 text-sm break-words whitespace-pre-wrap text-fg"
                aria-label={partsText(item.parts)}
              >
                {#each item.parts as part}
                  {#if part.type === 'text'}{part.text}{:else}<PartChip {part} {owner} />{/if}
                {/each}
              </div>
              {#if item.from?.kind === 'extension'}
                <span class="pt-0.5 text-xs text-muted">sent by <span class="font-mono">{item.from.id}</span></span>
              {/if}

              <div class="flex shrink-0 items-center gap-0.5">
                {#if running || held}
                  <IconButton
                    size="sm"
                    tooltip={sendTooltip(item)}
                    tooltipSide="top"
                    disabled={rowBusy}
                    onclick={() => void act(item.submissionId, () => controller.sendQueuedNow(item))}
                  >
                    <Icon icon={ArrowRight02Icon} size={13} />
                  </IconButton>
                {/if}
                <IconButton
                  size="sm"
                  tooltip="Edit in composer"
                  tooltipSide="top"
                  disabled={rowBusy}
                  onclick={() =>
                    void act(item.submissionId, async () => {
                      if (await controller.editQueued(item)) {
                        await tick()
                        onEdited?.()
                      }
                    })}
                >
                  <Icon icon={PencilEdit02Icon} size={13} />
                </IconButton>
                <IconButton
                  size="sm"
                  tone="danger"
                  tooltip="Cancel queued message"
                  tooltipSide="top"
                  disabled={rowBusy}
                  onclick={() =>
                    void act(item.submissionId, async () => {
                      await controller.withdraw(item.submissionId)
                    })}
                >
                  <Icon icon={Delete02Icon} size={13} />
                </IconButton>
              </div>
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if showStrip}
      <div data-slot="composer-dock-tabs" class="flex h-8 items-center gap-1.5 px-2 text-xs">
        {#if activeAgentCount > 0}
          <button
            type="button"
            aria-expanded={effectiveTab === 'agents'}
            class={cn(
              'flex min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-2 py-1 font-mono text-2xs transition-colors focus-visible:shadow-focus-ring focus-visible:outline-none',
              effectiveTab === 'agents' ? 'bg-raised text-bright' : 'text-fg hover:bg-fg/6'
            )}
            onclick={() => (activeTab = effectiveTab === 'agents' ? null : 'agents')}
          >
            <Spinner size={11} class="shrink-0 text-accent" />
            {#if soleTeam}
              <span class="truncate font-semibold">#{soleTeam.name}</span>
              <span class="shrink-0 text-accent tabular-nums">{soleTeam.activeCount}/{soleTeam.members.length}</span>
            {:else}
              <span class="font-semibold tabular-nums">{formatCount(activeAgentCount, 'agent')}</span>
            {/if}
            {#if unread > 0}
              <span class="size-1.5 shrink-0 rounded-full bg-accent" aria-label={`${unread} unread`}></span>
            {/if}
          </button>
        {/if}

        {#if queue.length > 0}
          <button
            type="button"
            aria-expanded={effectiveTab === 'queue'}
            class={cn(
              'flex shrink-0 cursor-pointer items-center gap-1.5 rounded-md px-2 py-1 font-mono text-2xs transition-colors focus-visible:shadow-focus-ring focus-visible:outline-none',
              effectiveTab === 'queue'
                ? 'bg-raised text-bright'
                : held
                  ? 'text-warning hover:bg-fg/6'
                  : 'text-muted hover:bg-fg/6 hover:text-fg'
            )}
            onclick={() => (activeTab = effectiveTab === 'queue' ? null : 'queue')}
          >
            <span class="tabular-nums">{queue.length} queued</span>
          </button>
        {/if}
      </div>
    {/if}
  </div>
{/if}
