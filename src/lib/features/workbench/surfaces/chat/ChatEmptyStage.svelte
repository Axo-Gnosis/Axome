<script lang="ts">
  import * as Alert from '$lib/components/ui/alert'
  import { BlurFade } from '$lib/components/ui/blur-fade'
  import { Button } from '$lib/components/ui/button'
  import { Kbd } from '$lib/components/ui/kbd'
  import { getActiveTerminals, getAllFinishedTerminals } from '$lib/features/active-work/state.svelte'
  import { openRightPanel } from '$lib/features/app-shell/rightPanel.svelte'
  import { DEFAULT_PERSONA_DESCRIPTION } from '$lib/features/chat/format'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { formatShortcut } from '$lib/features/command-palette/shortcuts/spec'
  import { openCommandPaletteWithSearch } from '$lib/features/command-palette/state.svelte'
  import { getChatRows } from '$lib/features/inbox/state.svelte'
  import {
    chatsHomeLabel,
    getMachines,
    isMachineConnected,
    isSpaceFolder,
    machineName
  } from '$lib/features/machines/state.svelte'
  import { ensureProjectBrief, getProjectBranch, getProjectRows } from '$lib/features/projects/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { openSettingsPage } from '$lib/features/settings/dialog/actions'
  import { startDefaultShell } from '$lib/features/shells/service.svelte'
  import { getOpenTabFolders } from '$lib/features/workbench/rightPane.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatAgentInfo } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { hostOf, splitLocation } from '$lib/utils/location'
  import {
    ArrowRight01Icon,
    ArrowUp01Icon,
    ComputerIcon,
    Folder01Icon,
    GitBranchIcon,
    Search01Icon,
    ServerStack01Icon,
    TerminalIcon,
    UserIcon
  } from '@hugeicons/core-free-icons'
  import { untrack } from 'svelte'
  import { draftGreeting } from './greetings'

  interface MachineOption {
    host: string | null
    label: string
    folderPath: string | null
    selected: boolean
    offline: boolean
    branch: string | null
  }

  let {
    folderPath,
    ready,
    personas,
    selectedAgent,
    personaDisabled,
    onSelectPersona,
    onSelectMachine,
    catalogMessage
  }: {
    folderPath: string
    /** The chat's agents are known, so the headline can be chosen for what the stage shows. */
    ready: boolean
    personas: ChatAgentInfo[]
    selectedAgent: string | null
    personaDisabled: boolean
    onSelectPersona: (agent: string | null) => void
    onSelectMachine: (folderPath: string) => void
    catalogMessage: string | null
  } = $props()

  const greeting = $derived(ready ? draftGreeting(personas.length > 0) : null)

  // One row of cards; the rest wait behind "All agents".
  const ROW = 4
  let showAll = $state(false)

  const personaCards = $derived([
    { name: null, label: 'Default', description: DEFAULT_PERSONA_DESCRIPTION },
    ...personas.map((agent) => ({ name: agent.name, label: agent.name, description: agent.description }))
  ])
  const shownCards = $derived.by(() => {
    if (showAll || personaCards.length <= ROW) return personaCards
    const row = personaCards.slice(0, ROW)
    // The chosen agent is never hidden: it takes the row's last place.
    const chosen = personaCards.find((card) => card.name === selectedAgent)
    if (chosen && !row.includes(chosen)) row[ROW - 1] = chosen
    return row
  })

  const findFileKey = $derived(formatShortcut(getCommandShortcut('files.show')))
  const newTerminalKey = $derived(formatShortcut(getCommandShortcut('new-terminal')))

  function radioCardClass(selected: boolean, extra?: string) {
    return cn(
      'relative h-auto min-w-0 flex-col items-stretch justify-start gap-1 overflow-hidden px-3 py-2.5 text-left font-normal',
      selected &&
        'border-accent before:pointer-events-none before:absolute before:inset-0 before:bg-accent-bg hover:border-accent',
      extra
    )
  }

  const machineOptions = $derived.by<MachineOption[]>(() => {
    const currentHost = hostOf(folderPath)
    const space = isSpaceFolder(folderPath)
    const targetPath = splitLocation(folderPath).path
    const byHost = new Map<string | null, string | null>()

    if (space) {
      byHost.set(null, chatsHomeLabel(null) ?? (currentHost === null ? folderPath : null))
      for (const machine of getMachines()) {
        byHost.set(machine.id, chatsHomeLabel(machine.id))
      }
    } else {
      byHost.set(currentHost, folderPath)
      const collect = (path: string) => {
        if (splitLocation(path).path !== targetPath) return
        const host = hostOf(path)
        if (!byHost.has(host)) byHost.set(host, path)
      }
      for (const row of getProjectRows()) collect(row.folderPath)
      for (const row of getChatRows()) collect(row.folderPath)
      for (const run of getActiveTerminals()) collect(run.folderPath)
      for (const run of getAllFinishedTerminals()) collect(run.folderPath)
      for (const path of getOpenTabFolders()) collect(path)
    }

    if (byHost.size <= 1) return []

    const entries: MachineOption[] = []
    for (const [host, path] of byHost) {
      const offline = !isMachineConnected(host) || !path
      const selected = host === currentHost
      const branch = offline || !path ? null : getProjectBranch(path, selected)
      entries.push({
        host,
        label: machineName(host),
        folderPath: path,
        selected,
        offline,
        branch
      })
    }

    entries.sort((a, b) => {
      if (a.host === null) return -1
      if (b.host === null) return 1
      return a.label.localeCompare(b.label)
    })
    return entries
  })

  $effect(() => {
    if (isSpaceFolder(folderPath)) return
    const paths = machineOptions.flatMap((m) => (!m.offline && !m.selected && m.folderPath ? [m.folderPath] : []))
    untrack(() => {
      for (const path of paths) ensureProjectBrief(path)
    })
  })
</script>

<!-- Sits on the composer: bottom-left of the transcript column, as wide as the input below it. -->
<div data-slot="chat-empty-stage" class="@container flex w-full flex-col gap-6 pb-3">
  {#if greeting}
    <BlurFade delay={0.04} duration={0.5} offset={10}>
      <header data-slot="chat-hero" class="flex min-w-0 flex-col gap-1">
        <h1 class="text-4xl font-bold text-bright">{greeting.header}</h1>
        <p class="text-base text-muted">{greeting.sub}</p>
      </header>
    </BlurFade>
  {/if}

  {#if personas.length > 0}
    <BlurFade delay={0.08} duration={0.4} offset={8}>
      <section class="flex flex-col gap-2.5">
        <div class="flex items-center justify-between gap-3">
          <h2 class="m-0 text-xs font-semibold tracking-wide text-muted uppercase">Who should work on this?</h2>
          {#if personaCards.length > ROW}
            <Button
              variant="text"
              size="xs"
              class="gap-1 p-0"
              aria-expanded={showAll}
              onclick={() => (showAll = !showAll)}
            >
              {showAll ? 'Fewer agents' : 'All agents'}
              <Icon icon={showAll ? ArrowUp01Icon : ArrowRight01Icon} size={12} />
            </Button>
          {/if}
        </div>
        <div role="radiogroup" aria-label="Persona" class="grid grid-cols-2 gap-2 @2xl:grid-cols-4">
          {#each shownCards as card (card.label)}
            {@const selected = card.name === selectedAgent}
            <Button
              variant="default"
              role="radio"
              aria-checked={selected}
              disabled={personaDisabled}
              class={radioCardClass(selected, 'whitespace-normal')}
              onclick={() => !selected && onSelectPersona(card.name)}
            >
              <span class="relative flex min-w-0 items-center gap-1.5 text-sm font-semibold text-bright">
                <Icon icon={UserIcon} size={14} class="shrink-0 text-muted" />
                <span class="truncate">{card.label}</span>
              </span>
              {#if card.description}
                <span class="relative line-clamp-2 text-xs text-muted">{card.description}</span>
              {/if}
            </Button>
          {/each}
        </div>
        <p class="font-mono text-xs text-subtle">
          New chats here start with this agent. Switch per chat from the composer.
        </p>
      </section>
    </BlurFade>
  {/if}

  {#if machineOptions.length > 1}
    <BlurFade delay={0.12} duration={0.4} offset={8}>
      <section class="flex flex-col gap-2">
        <h2 class="m-0 text-xs font-semibold tracking-wide text-muted uppercase">Which machine?</h2>
        <div role="radiogroup" aria-label="Machine" class="grid grid-cols-2 gap-2 @xl:grid-cols-3">
          {#each machineOptions as machine (machine.host ?? '')}
            <Button
              variant="default"
              role="radio"
              aria-checked={machine.selected}
              disabled={machine.offline || !machine.folderPath}
              class={radioCardClass(machine.selected, machine.offline ? 'opacity-50' : undefined)}
              onclick={() => {
                if (machine.folderPath && !machine.selected) onSelectMachine(machine.folderPath)
              }}
            >
              <span class="relative flex min-w-0 items-center gap-1.5 text-sm font-semibold text-bright">
                <Icon
                  icon={machine.host === null ? ComputerIcon : ServerStack01Icon}
                  size={14}
                  class={cn('shrink-0', machine.selected ? 'text-accent' : 'text-muted')}
                />
                <span class="truncate">{machine.label}</span>
              </span>
              <span class="relative flex min-w-0 items-center gap-1 font-mono text-xs text-muted">
                {#if machine.offline}
                  <span class="text-subtle">Offline</span>
                {:else if machine.branch}
                  <Icon icon={GitBranchIcon} size={11} class="shrink-0 text-subtle" />
                  <span class="truncate">{machine.branch}</span>
                {:else}
                  <span class="text-subtle">Ready</span>
                {/if}
              </span>
            </Button>
          {/each}
        </div>
      </section>
    </BlurFade>
  {/if}

  <BlurFade delay={0.16} duration={0.4} offset={8}>
    <div class="flex flex-wrap items-center gap-2">
      <Button variant="default" size="sm" onclick={() => openCommandPaletteWithSearch('/ ')}>
        <Icon icon={Search01Icon} size={13} class="text-muted" />
        <span>Find a File</span>
        {#if findFileKey}<Kbd class="h-5 min-w-5 px-1 text-2xs">{findFileKey}</Kbd>{/if}
      </Button>
      <Button
        variant="default"
        size="sm"
        onclick={() =>
          void startDefaultShell(folderPath).catch((error) =>
            notify.error('Open terminal failed', getErrorMessage(error))
          )}
      >
        <Icon icon={TerminalIcon} size={13} class="text-muted" />
        <span>New Terminal</span>
        {#if newTerminalKey}<Kbd class="h-5 min-w-5 px-1 text-2xs">{newTerminalKey}</Kbd>{/if}
      </Button>
      <Button variant="default" size="sm" onclick={() => openRightPanel('files')}>
        <Icon icon={Folder01Icon} size={13} class="text-muted" />
        <span>Show Files</span>
      </Button>
    </div>
  </BlurFade>

  {#if catalogMessage}
    <BlurFade delay={0.22} duration={0.4} offset={8}>
      <Alert.Root variant="danger" class="flex items-center justify-between gap-3">
        <Alert.Description>{catalogMessage}</Alert.Description>
        <Button size="sm" onclick={() => openSettingsPage('providers')}>Sign In</Button>
      </Alert.Root>
    </BlurFade>
  {/if}
</div>
