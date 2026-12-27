<!--
  @component
  BoardComposer — unified Agent Board composer using PromptInput without toolbar controls.
  Supports @ files, # notes, and inline ! wake targets (teams + agents + !all); disables / commands.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import {
    teamDisplayName,
    type AgentRosterItem,
    type TeamRosterGroup
  } from '$lib/features/chat/agentRoster'
  import { PromptInput } from '$lib/features/chat/elements/prompt-input'
  import { formatCount, formatList } from '$lib/features/chat/format'
  import { ChatKeys, setChatKeys } from '$lib/features/chat/keymap/router.svelte'
  import { partsText } from '$lib/features/chat/parts/parts'
  import { ensureNotes, pickNotes } from '$lib/features/notes/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import type { ChatPart } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { untrack } from 'svelte'

  let {
    folderPath,
    rootSessionId,
    readOnly,
    folderGone,
    canSteerMidTurn,
    teams = [],
    agents = [],
    onReopen,
    onSent
  }: {
    folderPath: string
    rootSessionId: string
    readOnly: boolean
    folderGone: boolean
    canSteerMidTurn: boolean
    teams?: readonly TeamRosterGroup[]
    agents?: readonly AgentRosterItem[]
    onReopen?: () => void
    onSent?: () => void
  } = $props()

  // PromptInput needs a chat key router for send/newline/suggestion navigation.
  const keys = setChatKeys(new ChatKeys())

  let parts = $state<ChatPart[]>([])
  let sending = $state(false)
  let composer = $state<PromptInput>()
  let selectedTargets = $state<string[]>([])

  $effect(() => {
    const folder = folderPath
    const gone = folderGone
    if (!gone) untrack(() => void ensureNotes(folder))
  })

  export function insertTarget(id: string, label: string): void {
    composer?.insertTarget(id, label)
  }

  const disabled = $derived(folderGone || readOnly || sending)
  const owner = $derived({ folderPath, sessionId: rootSessionId })
  const activeChildCount = $derived(agents.filter((a) => a.status === 'active').length)
  const idleChildCount = $derived(agents.length - activeChildCount)

  const wakeTargets = $derived.by(() => {
    const options = [
      { id: 'all', label: '!all', detail: 'All active agents' },
      ...teams.map((t) => ({
        id: t.key,
        label: `!${t.name}`,
        detail:
          t.activeCount > 0 ? `team · ${t.activeCount}/${t.members.length} live` : `team · ${t.members.length} idle`
      })),
      ...agents.map((a) => ({
        id: a.sessionId,
        label: `!${a.label}`,
        detail: [
          a.team ? `#${teamDisplayName(a.team)}` : null,
          a.status === 'active' ? 'live' : a.status === 'failed' ? 'failed' : 'idle'
        ]
          .filter(Boolean)
          .join(' · ')
      }))
    ]
    return {
      group: 'Target',
      options: (query: string) => {
        const q = query.toLowerCase()
        return options.filter(
          (opt) =>
            !q ||
            opt.label.toLowerCase().includes(q) ||
            opt.id.toLowerCase().includes(q) ||
            opt.detail.toLowerCase().includes(q)
        )
      },
      onChange: (ids: string[]) => {
        selectedTargets = ids
      }
    }
  })

  const wakeList = $derived.by(() => {
    if (selectedTargets.length === 0 || selectedTargets.includes('all')) return null
    return [...new Set(selectedTargets)]
  })

  const targetCaption = $derived.by(() => {
    const turnNote = canSteerMidTurn ? '' : ' (after current turn)'
    const picked = wakeList
    if (!picked) {
      const idlePart = idleChildCount > 0 ? ` · ${idleChildCount} idle` : ''
      if (activeChildCount > 0) {
        return `Broadcasts to ${formatCount(activeChildCount, 'live agent')}${idlePart}${turnNote}`
      }
      return idleChildCount > 0 ? `No active agents · tag !agent to wake${idlePart}` : 'No active agents yet'
    }
    const activeNames: string[] = []
    const idleNames: string[] = []
    const teamNames: string[] = []
    for (const id of picked) {
      const team = teams.find((t) => t.key === id)
      if (team) {
        teamNames.push(`#${team.name}`)
        continue
      }
      const agent = agents.find((a) => a.sessionId === id)
      const name = agent?.label ?? id
      if (agent?.status === 'active') activeNames.push(name)
      else idleNames.push(name)
    }
    const summary: string[] = []
    if (teamNames.length) summary.push(`Wakes ${formatList(teamNames)}`)
    if (activeNames.length) summary.push(`Steers ${formatList(activeNames)}${turnNote}`)
    if (idleNames.length) summary.push(`Revives ${formatList(idleNames)}`)
    return summary.length ? summary.join(' · ') : 'Sends to selected targets'
  })

  async function submit() {
    const body = partsText(parts).trim()
    if (!body || disabled) return
    sending = true
    try {
      await backend.chat.boardPost(folderPath, rootSessionId, body, wakeList)
      parts = []
      selectedTargets = []
      onSent?.()
    } catch (error) {
      notify.error('Could not post to board', getErrorMessage(error))
    } finally {
      sending = false
    }
  }
</script>

<div class="shrink-0 border-t border-edge bg-ground px-2.5 py-2" {@attach keys.listen}>
  {#if folderGone}
    <div class="rounded border border-edge bg-surface px-2.5 py-1.5 text-center text-xs text-muted">
      Folder missing — read-only
    </div>
  {:else if readOnly}
    <div class="flex items-center justify-between gap-2 rounded border border-edge bg-surface px-2.5 py-1.5 text-xs">
      <span class="min-w-0 truncate text-muted">Chat is done — read-only</span>
      {#if onReopen}
        <Button variant="outline" size="xs" onclick={onReopen}>Reopen</Button>
      {/if}
    </div>
  {:else}
    <div>
      <PromptInput
        bind:this={composer}
        bind:parts
        {owner}
        commands={[]}
        notes={(query) => pickNotes(folderPath, query)}
        targets={wakeTargets}
        predict={false}
        {disabled}
        placeholder="Post to board (!agent or !team to target)…"
        class="rounded-lg"
        onSubmit={submit}
      />

      <p class="mt-1 truncate px-0.5 text-2xs text-subtle" title={targetCaption}>
        {targetCaption}
      </p>
    </div>
  {/if}
</div>
