<!--
  @component
  TurnAgentsCard — collapsible turn-end summary of subagents that completed in this turn,
  modeled after TurnChangesCard. Click any row to open that agent's side chat tab.
-->

<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { groupAgentTeams, type AgentRosterItem } from '$lib/features/chat/agentRoster'
  import { getBoardStore } from '$lib/features/chat/board.svelte'
  import AgentRosterRow from '$lib/features/chat/elements/AgentRosterRow.svelte'
  import { formatCount } from '$lib/features/chat/format'
  import type { TurnAgentCompletion } from '$lib/features/chat/jobs'
  import type { Turn } from '$lib/features/chat/turns'
  import { openAgentChatTab } from '$lib/features/workbench/rightPane.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatBoardParticipant, ChatBoardTeamSummary, ChatJob } from '$lib/types/backend'
  import { AlertCircleIcon, Cancel01Icon, CheckmarkCircle02Icon, HashIcon } from '@hugeicons/core-free-icons'
  import { disclose } from './disclose'
  import { getTranscriptRowMemory } from './rowMemory.svelte'

  let {
    turn,
    completions,
    folderPath,
    rootSessionId,
    liveJobs,
    now,
    onOpenJob,
    onOpenBoard
  }: {
    turn: Turn
    completions: readonly TurnAgentCompletion[]
    folderPath: string
    rootSessionId: string | null
    liveJobs: readonly ChatJob[]
    now: number
    onOpenJob?: (ref?: string) => void
    onOpenBoard?: () => void
  } = $props()

  const store = $derived(rootSessionId ? getBoardStore(folderPath, rootSessionId) : undefined)
  const memory = getTranscriptRowMemory()
  const openKey = $derived(`turn-agents:${turn.id}`)
  const open = $derived(memory.get(openKey, false))

  const rows = $derived.by<AgentRosterItem[]>(() => {
    const participantByJob = new Map<string, ChatBoardParticipant>()
    if (store) {
      for (const participant of store.participants.values()) {
        if (participant.jobId) participantByJob.set(participant.jobId, participant)
      }
    }
    const liveByJob = new Map<string, ChatJob>()
    for (const job of liveJobs) {
      if (job.kind.kind === 'child') liveByJob.set(job.id, job)
    }

    return completions.map((completion) => {
      const participant = participantByJob.get(completion.jobId)
      const live = liveByJob.get(completion.jobId)
      const liveChild = live?.kind.kind === 'child' ? live.kind : null
      const team: ChatBoardTeamSummary | null =
        participant?.team ??
        (liveChild?.team && rootSessionId
          ? {
              ownerSessionId: rootSessionId,
              teamId: liveChild.team.id,
              name: liveChild.team.name,
              member: liveChild.team.member
            }
          : completion.team
            ? {
                ownerSessionId: rootSessionId ?? '',
                teamId: completion.team.id,
                name: completion.team.name,
                member: completion.team.member
              }
            : null)
      const sessionId = participant?.sessionId ?? liveChild?.sessionId ?? completion.jobId
      const label = participant?.label ?? team?.member ?? completion.name ?? completion.agent ?? completion.jobId
      const durationMs =
        completion.startedAt && completion.endedAt
          ? Math.max(0, Date.parse(completion.endedAt) - Date.parse(completion.startedAt))
          : null
      const activity =
        completion.summary ??
        (completion.outcome === 'failed' ? 'failed' : completion.outcome === 'stopped' ? 'stopped' : 'done')

      return {
        sessionId,
        jobId: completion.jobId,
        label,
        team,
        status: completion.outcome,
        activity,
        startedAt: null,
        durationMs: Number.isFinite(durationMs) ? durationMs : null
      }
    })
  })

  const teams = $derived(groupAgentTeams(rows))
  const soloAgents = $derived(rows.filter((row) => !row.team))
  const soleTeam = $derived(teams.length === 1 && soloAgents.length === 0 ? teams[0] : null)
  const doneCount = $derived(rows.filter((row) => row.status === 'done').length)
  const failedCount = $derived(rows.filter((row) => row.status === 'failed').length)
  const stoppedCount = $derived(rows.filter((row) => row.status === 'stopped').length)

  function openAgent(item: AgentRosterItem) {
    if (rootSessionId && item.sessionId !== item.jobId) {
      openAgentChatTab(folderPath, item.sessionId, rootSessionId, item.label)
    } else if (item.jobId && onOpenJob) {
      onOpenJob(item.jobId)
    } else {
      onOpenBoard?.()
    }
  }
</script>

{#if rows.length > 0}
  <div data-slot="turn-agents-card" class="overflow-hidden rounded-lg border border-edge bg-surface">
    <div class="flex min-w-0 items-center gap-2 px-3 py-1.5">
      <button
        type="button"
        aria-expanded={open}
        onclick={() => memory.set(openKey, !open, false)}
        class="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded text-left text-sm text-fg transition-colors hover:text-bright focus-visible:shadow-focus-ring focus-visible:outline-none"
      >
        <DisclosureChevron {open} size={14} class="shrink-0 text-muted" />
        {#if failedCount > 0}
          <Icon icon={AlertCircleIcon} size={13} class="shrink-0 text-danger" />
        {:else if doneCount === 0 && stoppedCount > 0}
          <Icon icon={Cancel01Icon} size={13} class="shrink-0 text-warning" />
        {:else}
          <Icon icon={CheckmarkCircle02Icon} size={13} class="shrink-0 text-success" />
        {/if}
        <span class="truncate font-medium">
          {#if soleTeam}
            <span class="font-mono">#{soleTeam.name}</span>
          {:else}
            {formatCount(rows.length, 'agent')}
          {/if}
        </span>
        <span class="flex shrink-0 items-center gap-1.5 font-mono text-xs tabular-nums">
          {#if doneCount > 0}<span class="text-success">{doneCount} done</span>{/if}
          {#if failedCount > 0}
            {#if doneCount > 0}<span class="text-subtle">·</span>{/if}
            <span class="text-danger">{failedCount} failed</span>
          {/if}
          {#if stoppedCount > 0}
            {#if doneCount > 0 || failedCount > 0}<span class="text-subtle">·</span>{/if}
            <span class="text-warning">{stoppedCount} stopped</span>
          {/if}
        </span>
      </button>
      {#if onOpenBoard}
        <Button type="button" variant="outline" size="xs" onclick={onOpenBoard}>Board</Button>
      {/if}
    </div>

    {#if open}
      <div data-disclose transition:disclose class="flex flex-col border-t border-edge bg-ground py-1">
        {#each teams as team, idx (team.key)}
          <div class={idx > 0 ? 'mt-1 border-t border-edge/60 pt-1' : ''}>
            <div class="flex items-center gap-1.5 px-2.5 py-1 text-2xs">
              <Icon icon={HashIcon} size={11} class="shrink-0 text-accent" />
              <span class="font-mono font-semibold text-bright">{team.name}</span>
              <span class="font-mono text-muted tabular-nums">{formatCount(team.members.length, 'member')}</span>
            </div>
            <div class="relative">
              <div class="pointer-events-none absolute top-0 bottom-0 left-3 w-px bg-edge"></div>
              {#each team.members as member (member.sessionId)}
                <AgentRosterRow agent={member} {now} indented onOpen={() => openAgent(member)} />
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
            <AgentRosterRow {agent} {now} onOpen={() => openAgent(agent)} />
          {/each}
        {/if}
      </div>
    {/if}
  </div>
{/if}
