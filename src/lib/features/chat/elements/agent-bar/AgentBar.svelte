<!--
  @component
  AgentBar — persistent agent & team status bar docked above the main chat composer.
  Disappears when no subagents/teams exist; expands upward to show solo agents, team groups, or both.
-->

<script lang="ts">
  import { Button, IconButton } from '$lib/components/ui/button'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { Spinner } from '$lib/components/ui/progress'
  import { buildAgentRoster, groupAgentTeams, stopAgentJob, type AgentRosterItem } from '$lib/features/chat/agentRoster'
  import { boardUnreadCount, getBoardStore, retainBoard } from '$lib/features/chat/board.svelte'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import AgentRosterRow from '$lib/features/chat/elements/AgentRosterRow.svelte'
  import { formatCount, formatDuration, plainFirstLine } from '$lib/features/chat/format'
  import { openAgentChatTab } from '$lib/features/workbench/rightPane.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatBoardMessage } from '$lib/types/backend'
  import {
    AlertCircleIcon,
    ArrowUpRight01Icon,
    Cancel01Icon,
    CheckmarkCircle02Icon,
    EyeIcon,
    EyeOffIcon,
    HashIcon
  } from '@hugeicons/core-free-icons'

  let {
    controller,
    folderPath,
    rootSessionId,
    now,
    expanded = $bindable(false),
    showStopped = $bindable(false),
    onOpenBoard
  }: {
    controller: ChatController
    folderPath: string
    rootSessionId: string
    now: number
    expanded?: boolean
    showStopped?: boolean
    onOpenBoard: () => void
  } = $props()

  $effect(() => {
    const id = rootSessionId
    if (!id) return
    return retainBoard(folderPath, id)
  })

  const store = $derived(getBoardStore(folderPath, rootSessionId))
  const liveJobs = $derived(controller.state?.live.jobs ?? [])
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
    buildAgentRoster({
      rootSessionId,
      participants: store?.participants,
      liveJobs,
      latestResults: latestResultBySession,
      idleLabel: 'done'
    })
  )

  const stoppedCount = $derived(allAgents.filter((row) => row.status === 'stopped').length)
  const agents = $derived(showStopped ? allAgents : allAgents.filter((row) => row.status !== 'stopped'))
  const teams = $derived(groupAgentTeams(agents, store?.messages))
  const soloAgents = $derived(agents.filter((row) => !row.team))
  const totalAgents = $derived(agents.length)
  const hasAnyAgents = $derived(allAgents.length > 0)
  const activeCount = $derived(agents.filter((row) => row.status === 'active').length)
  const failedCount = $derived(agents.filter((row) => row.status === 'failed').length)
  const doneCount = $derived(agents.filter((row) => row.status === 'done').length)
  const earliestActiveStart = $derived.by(() => {
    let min: number | null = null
    for (const row of agents) {
      if (row.startedAt !== null && (min === null || row.startedAt < min)) min = row.startedAt
    }
    return min
  })

  const soleTeam = $derived(teams.length === 1 && soloAgents.length === 0 ? teams[0] : null)
  const canKill = $derived(controller.connection === 'live' && !controller.readOnly)

  function openAgent(row: AgentRosterItem) {
    openAgentChatTab(folderPath, row.sessionId, rootSessionId, row.label)
  }

  function msgSender(msg: ChatBoardMessage): string {
    return msg.from.kind === 'user' ? 'you' : msg.from.label
  }
</script>

{#if hasAnyAgents}
  <div data-slot="agent-bar" class="mb-1.5 overflow-hidden rounded-lg border border-edge bg-surface">
    {#if expanded && totalAgents > 0}
      <div class="max-h-60 overflow-y-auto border-b border-edge/80 bg-ground/40 py-1">
        {#each teams as team, idx (team.key)}
          <div class={idx > 0 ? 'mt-1 border-t border-edge/60 pt-1' : ''}>
            <div class="flex items-center gap-1.5 px-2.5 py-1 text-2xs">
              <Icon icon={HashIcon} size={11} class="shrink-0 text-accent" />
              <span class="font-mono font-semibold text-bright">{team.name}</span>
              <span class="font-mono text-muted tabular-nums">
                {team.activeCount}/{team.members.length} live
              </span>
              {#if team.msgCount > 0}
                <span class="text-subtle">·</span>
                <span class="font-mono text-subtle tabular-nums">{formatCount(team.msgCount, 'msg')}</span>
              {/if}
            </div>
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

        {#if soloAgents.length > 0}
          {#if teams.length > 0}
            <div
              class="mt-1 border-t border-edge/60 px-2.5 pt-1.5 pb-0.5 font-mono text-2xs font-medium tracking-wider text-subtle uppercase"
            >
              Solo agents
            </div>
          {/if}
          {#each soloAgents as agent (agent.sessionId)}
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
    {/if}

    <!-- Persistent summary bar -->
    <div class="flex h-7.5 items-center gap-1.5 pr-1.5 pl-2">
      <button
        type="button"
        aria-expanded={expanded}
        class="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-left text-xs focus-visible:shadow-focus-ring focus-visible:outline-none"
        onclick={() => (expanded = !expanded)}
      >
        <DisclosureChevron open={expanded} size={13} class="shrink-0 text-muted" />
        {#if activeCount > 0}
          <Spinner size={12} class="shrink-0 text-accent" />
        {:else if failedCount > 0}
          <Icon icon={AlertCircleIcon} size={13} class="shrink-0 text-danger" />
        {:else if totalAgents === 0 && stoppedCount > 0}
          <Icon icon={Cancel01Icon} size={13} class="shrink-0 text-warning" />
        {:else}
          <Icon icon={CheckmarkCircle02Icon} size={13} class="shrink-0 text-success" />
        {/if}

        <span class="flex min-w-0 items-center gap-1.5 truncate font-mono text-2xs">
          {#if totalAgents === 0 && stoppedCount > 0}
            <span class="font-semibold text-muted tabular-nums">{formatCount(stoppedCount, 'stopped agent')}</span>
          {:else if soleTeam}
            <span class="font-semibold text-bright">#{soleTeam.name}</span>
            {#if soleTeam.activeCount > 0}
              <span class="text-accent tabular-nums">{soleTeam.activeCount}/{soleTeam.members.length} live</span>
            {:else}
              <span class="text-success tabular-nums">{soleTeam.members.length} done</span>
            {/if}
            {#if soleTeam.msgCount > 0}
              <span class="text-subtle">·</span>
              <span class="text-muted tabular-nums">{formatCount(soleTeam.msgCount, 'msg')}</span>
            {/if}
          {:else}
            <span class="font-semibold text-bright tabular-nums">{formatCount(totalAgents, 'agent')}</span>
            {#if activeCount > 0}
              <span class="text-accent tabular-nums">{activeCount} live</span>
            {/if}
            {#if doneCount > 0}
              {#if activeCount > 0}<span class="text-subtle">·</span>{/if}
              <span class="text-success tabular-nums">{doneCount} done</span>
            {/if}
            {#if failedCount > 0}
              <span class="text-subtle">·</span>
              <span class="text-danger tabular-nums">{failedCount} failed</span>
            {/if}
          {/if}
          {#if earliestActiveStart !== null}
            <span class="text-subtle">·</span>
            <span class="text-muted tabular-nums">{formatDuration(Math.max(0, now - earliestActiveStart))}</span>
          {/if}
        </span>
      </button>

      {#if stoppedCount > 0}
        <IconButton
          size="sm"
          class="h-5.5 w-5.5 shrink-0"
          tooltip={showStopped ? 'Hide stopped agents' : `Show ${formatCount(stoppedCount, 'stopped agent')}`}
          onclick={() => (showStopped = !showStopped)}
        >
          {#if showStopped}
            <Icon icon={EyeOffIcon} size={12} />
          {:else}
            <Icon icon={EyeIcon} size={12} />
          {/if}
        </IconButton>
      {/if}

      <Button
        variant="ghost"
        size="xs"
        class="h-5.5 shrink-0 gap-1 px-1.5 text-2xs text-muted hover:text-bright"
        onclick={onOpenBoard}
      >
        <span>Board</span>
        {#if unread > 0}
          <span
            class="rounded-full bg-accent px-1 font-mono text-2xs leading-tight font-semibold text-on-accent tabular-nums"
          >
            {unread > 99 ? '99+' : unread}
          </span>
        {/if}
        <Icon icon={ArrowUpRight01Icon} size={11} />
      </Button>
    </div>
  </div>
{/if}
