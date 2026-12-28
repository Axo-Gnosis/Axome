<!--
  @component
  AgentBoardPanel — right-sidebar Agent Board:
  Active Now live radar + feed filter chips + unified chronological transcript feed + always-on !/@/# composer.
-->

<script lang="ts">
  import { tick } from 'svelte'
  import SidebarPanel from '$lib/components/layout/SidebarPanel.svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { Spinner } from '$lib/components/ui/progress'
  import { buildAgentRoster, groupAgentTeams, stopAgentJob, teamKey } from '$lib/features/chat/agentRoster'
  import { getBoardStore, loadOlderBoard, markBoardRead, retainBoard } from '$lib/features/chat/board.svelte'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import AgentRosterRow from '$lib/features/chat/elements/AgentRosterRow.svelte'
  import { formatCount } from '$lib/features/chat/format'
  import { transcriptJobs } from '$lib/features/chat/jobs'
  import type { ChatViewState } from '$lib/features/chat/viewState.svelte'
  import { openAgentChatTab } from '$lib/features/workbench/rightPane.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { EyeIcon, EyeOffIcon, HashIcon } from '@hugeicons/core-free-icons'
  import BoardComposer from './BoardComposer.svelte'
  import BoardMessage from './BoardMessage.svelte'
  import { deliverySummary, filterBoardMessages } from './boardFeed'

  let {
    controller,
    viewState,
    folderPath,
    rootSessionId,
    now
  }: {
    controller: ChatController
    viewState: ChatViewState
    folderPath: string
    rootSessionId: string | null
    now: number
  } = $props()

  $effect(() => {
    const id = rootSessionId
    if (!id) return
    return retainBoard(folderPath, id)
  })

  const store = $derived(rootSessionId ? getBoardStore(folderPath, rootSessionId) : undefined)
  const liveJobs = $derived(controller.state?.live.jobs ?? [])
  const jobIndex = $derived(transcriptJobs(controller.turns))
  const folderGone = $derived(controller.blocked?.kind === 'folderMissing')
  const readOnly = $derived(controller.readOnly || (store?.readOnly ?? false))
  const canSteerMidTurn = $derived(controller.capabilities?.canSteerMidTurn ?? true)
  const canKill = $derived(controller.connection === 'live' && !controller.readOnly)

  let showIdleAgents = $state(false)
  let expandedMessages = $state<Record<string, boolean>>({})
  let feedEl = $state<HTMLDivElement | null>(null)
  let boardComposer = $state<BoardComposer>()
  let stickToBottom = true

  const allAgents = $derived(
    buildAgentRoster({
      rootSessionId,
      participants: store?.participants,
      liveJobs,
      transcriptJobs: jobIndex,
      idleLabel: 'idle'
    })
  )

  const showStopped = $derived(viewState.showStoppedAgents)
  const stoppedSessionIds = $derived(new Set(allAgents.filter((a) => a.status === 'stopped').map((a) => a.sessionId)))
  const stoppedCount = $derived(stoppedSessionIds.size)
  const stoppedTeamKeys = $derived.by(() => {
    const totals = new Map<string, { total: number; stopped: number }>()
    for (const agent of allAgents) {
      if (!agent.team) continue
      const key = teamKey(agent.team)
      const counts = totals.get(key) ?? { total: 0, stopped: 0 }
      counts.total++
      if (agent.status === 'stopped') counts.stopped++
      totals.set(key, counts)
    }
    const keys = new Set<string>()
    for (const [key, counts] of totals) {
      if (counts.total > 0 && counts.stopped === counts.total) keys.add(key)
    }
    return keys
  })

  const visibleAgents = $derived(showStopped ? allAgents : allAgents.filter((a) => a.status !== 'stopped'))
  const activeAgents = $derived(visibleAgents.filter((a) => a.status === 'active'))
  const idleAgents = $derived(visibleAgents.filter((a) => a.status !== 'active'))
  const messages = $derived(store?.messages ?? [])

  const teams = $derived(
    groupAgentTeams(visibleAgents, messages, {
      includeMessageOnlyTeams: true,
      hiddenTeamKeys: showStopped ? undefined : stoppedTeamKeys
    })
  )

  const activeFilter = $derived.by(() => {
    const raw = viewState.boardFilter
    if (raw === 'all') return 'all'
    if (teams.some((t) => t.key === raw)) return raw
    if (visibleAgents.some((a) => a.sessionId === raw)) return raw
    return 'all'
  })

  const filteredMessages = $derived(
    filterBoardMessages({
      messages,
      activeFilter,
      teams,
      showStopped,
      stoppedSessionIds,
      stoppedTeamKeys
    })
  )

  // Keep Board marked read whenever it's mounted and messages arrive.
  $effect(() => {
    const s = store
    if (s && messages.length > 0) markBoardRead(s)
  })

  // Auto-scroll to bottom when the latest message changes while anchored at bottom.
  $effect(() => {
    const tailId = filteredMessages.at(-1)?.id
    if (tailId && stickToBottom) {
      void tick().then(() => {
        if (feedEl) feedEl.scrollTop = feedEl.scrollHeight
      })
    }
  })

  function handleFeedScroll() {
    if (!feedEl) return
    stickToBottom = feedEl.scrollHeight - feedEl.scrollTop - feedEl.clientHeight < 48
  }

  function openAgent(sessionId: string, label: string) {
    if (!rootSessionId) return
    openAgentChatTab(folderPath, sessionId, rootSessionId, label)
  }

  function toggleExpanded(id: string) {
    expandedMessages = { ...expandedMessages, [id]: !expandedMessages[id] }
  }

  async function handleLoadOlder() {
    if (!rootSessionId) return
    const prevHeight = feedEl?.scrollHeight ?? 0
    await loadOlderBoard(folderPath, rootSessionId, 50)
    await tick()
    if (feedEl) feedEl.scrollTop += feedEl.scrollHeight - prevHeight
  }
</script>

{#snippet filterPill(id: string, label: string, options?: { hash?: boolean; muted?: boolean })}
  <button
    type="button"
    aria-pressed={activeFilter === id}
    class={cn(
      'cursor-pointer rounded-sm px-1.5 py-0.5 font-mono text-2xs transition-colors focus-visible:shadow-focus-ring focus-visible:outline-none',
      options?.hash && 'inline-flex items-center gap-0.5',
      activeFilter === id ? 'bg-accent-bg font-medium text-accent' : 'text-muted hover:bg-surface hover:text-fg',
      options?.muted && 'opacity-60'
    )}
    onclick={() => (viewState.boardFilter = id)}
  >
    {#if options?.hash}<Icon icon={HashIcon} size={10} />{/if}
    {label}
  </button>
{/snippet}

<SidebarPanel title="Agent Board">
  {#snippet headerActions()}
    {#if activeAgents.length > 0}
      <span
        class="inline-flex items-center gap-1.5 rounded-full bg-accent-bg px-2 py-0.5 font-mono text-2xs text-accent tabular-nums"
      >
        <Spinner size={10} />
        {activeAgents.length} live
      </span>
    {:else if visibleAgents.length > 0}
      <span class="font-mono text-2xs text-subtle tabular-nums">{formatCount(visibleAgents.length, 'agent')}</span>
    {/if}
    {#if stoppedCount > 0}
      <IconButton
        tooltip={showStopped ? 'Hide stopped agents' : `Show ${formatCount(stoppedCount, 'stopped agent')}`}
        onclick={() => (viewState.showStoppedAgents = !viewState.showStoppedAgents)}
      >
        {#if showStopped}
          <Icon icon={EyeOffIcon} size={12} />
        {:else}
          <Icon icon={EyeIcon} size={12} />
        {/if}
      </IconButton>
    {/if}
  {/snippet}

  <div data-slot="agent-board" class="flex h-full min-h-0 flex-col bg-ground">
    <!-- Active Now live radar -->
    {#if visibleAgents.length > 0}
      <div class="shrink-0 border-b border-edge bg-surface/40">
        {#if activeAgents.length > 0}
          <div class="px-2.5 pt-1.5 pb-0.5 font-mono text-2xs font-medium tracking-wider text-subtle uppercase">
            Active now
          </div>
          <div class="max-h-40 overflow-y-auto pb-1">
            {#each activeAgents as agent (agent.sessionId)}
              <AgentRosterRow
                {agent}
                {now}
                {canKill}
                stopStyle="icon"
                showOpenButton={false}
                onOpen={() => openAgent(agent.sessionId, agent.label)}
                onStop={(e) => {
                  e.stopPropagation()
                  void stopAgentJob(controller, agent.jobId)
                }}
              />
            {/each}
          </div>
        {/if}

        {#if idleAgents.length > 0}
          <div class={activeAgents.length > 0 ? 'border-t border-edge/60' : ''}>
            <button
              type="button"
              class="flex h-7 w-full cursor-pointer items-center gap-1.5 px-2.5 text-left font-mono text-2xs text-muted hover:bg-fg/6 hover:text-fg focus-visible:shadow-focus-ring focus-visible:outline-none"
              onclick={() => (showIdleAgents = !showIdleAgents)}
            >
              <DisclosureChevron open={showIdleAgents} size={12} class="shrink-0" />
              <span>{formatCount(idleAgents.length, 'finished agent')}</span>
            </button>
            {#if showIdleAgents}
              <div class="max-h-36 overflow-y-auto pb-1">
                {#each idleAgents as agent (agent.sessionId)}
                  <AgentRosterRow
                    {agent}
                    {now}
                    compact
                    secondary="team"
                    onOpen={() => openAgent(agent.sessionId, agent.label)}
                  />
                {/each}
              </div>
            {/if}
          </div>
        {/if}
      </div>
    {/if}

    <!-- Filter strip -->
    {#if teams.length > 0 || visibleAgents.length > 0}
      <div class="flex shrink-0 flex-wrap items-center gap-1 border-b border-edge px-2.5 py-1.5">
        {@render filterPill('all', 'All')}
        {#each teams as team (team.key)}
          {@render filterPill(team.key, team.name, { hash: true })}
        {/each}
        {#each visibleAgents as agent (agent.sessionId)}
          {@render filterPill(agent.sessionId, agent.label, { muted: agent.status === 'stopped' })}
        {/each}
      </div>
    {/if}

    <!-- Unified Chat-Style Feed -->
    <div
      bind:this={feedEl}
      onscroll={handleFeedScroll}
      class="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto px-3.5 py-3"
    >
      {#if store?.error}
        <div class="rounded-lg border border-danger/40 bg-danger-bg px-3 py-2 text-xs text-danger-bright">
          {store.error}
        </div>
      {/if}

      {#if store?.hasMore}
        <div class="flex justify-center">
          <Button variant="ghost" size="xs" disabled={store.loadingOlder} onclick={() => void handleLoadOlder()}>
            {store.loadingOlder ? 'Loading…' : 'Load older messages'}
          </Button>
        </div>
      {/if}

      {#if filteredMessages.length === 0}
        <div class="flex flex-1 flex-col items-center justify-center gap-1 px-4 text-center">
          <p class="text-xs font-medium text-muted">
            {#if activeFilter !== 'all'}
              No messages for this filter
            {:else if !showStopped && stoppedCount > 0}
              {formatCount(stoppedCount, 'stopped agent')} hidden
            {:else}
              No agent activity yet
            {/if}
          </p>
          <p class="text-2xs text-subtle">
            {#if !showStopped && stoppedCount > 0 && activeFilter === 'all'}
              Use the eye button above to view stopped agents and their history.
            {:else}
              Tasks, agent messages, results, and board posts appear here as they happen.
            {/if}
          </p>
        </div>
      {:else}
        {#each filteredMessages as msg (msg.id)}
          <BoardMessage
            {msg}
            {folderPath}
            {rootSessionId}
            receipt={deliverySummary(store, msg)}
            expanded={!!expandedMessages[msg.id]}
            {readOnly}
            {folderGone}
            onToggleExpand={toggleExpanded}
            onReply={(id, label) => boardComposer?.insertTarget(id, label)}
            onOpenAgent={openAgent}
          />
        {/each}
      {/if}
    </div>

    <!-- Always-on Board Composer -->
    {#if rootSessionId}
      <BoardComposer
        bind:this={boardComposer}
        {folderPath}
        {rootSessionId}
        {readOnly}
        {folderGone}
        {canSteerMidTurn}
        {teams}
        agents={visibleAgents}
        onReopen={() => void controller.resume()}
        onSent={() => {
          stickToBottom = true
        }}
      />
    {/if}
  </div>
</SidebarPanel>
