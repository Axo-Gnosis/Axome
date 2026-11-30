<script lang="ts">
  import * as Alert from '$lib/components/ui/alert'
  import { BlurFade } from '$lib/components/ui/blur-fade'
  import { Button } from '$lib/components/ui/button'
  import { Kbd, KbdGroup } from '$lib/components/ui/kbd'
  import { MagicCard } from '$lib/components/ui/magic-card'
  import { StatusDot, statusToneText } from '$lib/components/ui/status-dot'
  import { getActiveWork } from '$lib/features/active-work/state.svelte'
  import { setLeftSidebarPinned } from '$lib/features/app-shell/leftSidebar.svelte'
  import { openRightPanel } from '$lib/features/app-shell/rightPanel.svelte'
  import { DEFAULT_PERSONA_DESCRIPTION } from '$lib/features/chat/format'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { splitShortcut } from '$lib/features/command-palette/shortcuts/spec'
  import { getGitSummary, gitChangedCount } from '$lib/features/git/state.svelte'
  import { projectName } from '$lib/features/projects/state.svelte'
  import { buildSessionItems, formatRowTime, isSessionSelected, type SessionItem } from '$lib/features/sessions/items'
  import { getSessionIndex } from '$lib/features/sessions/state.svelte'
  import { startDefaultShell } from '$lib/features/shells/service.svelte'
  import { getDefaultShellLabel } from '$lib/features/shells/state.svelte'
  import { openTaskRun } from '$lib/features/tasks/service.svelte'
  import { getTasksReactive } from '$lib/features/tasks/state.svelte'
  import { openSessionItem } from '$lib/features/workbench/actions.svelte'
  import { getOpenItems, getSelectedItem } from '$lib/features/workbench/openItems.svelte'
  import { createUntitledTextTab } from '$lib/features/workbench/rightPane.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import type { ChatAgentInfo } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { getPathColor } from '$lib/utils/pathColor'
  import { splitRemotePath } from '$lib/utils/paths'
  import {
    ChevronRightIcon,
    ComputerIcon,
    FilePlusCornerIcon,
    GitBranchIcon,
    MessagesSquareIcon,
    PlayIcon,
    ServerStack01Icon,
    TerminalIcon,
    UserIcon
  } from '@hugeicons/core-free-icons'

  const MAX_CONTINUE_ITEMS = 4

  let {
    folderPath,
    personas,
    selectedAgent,
    personaDisabled,
    onSelectPersona,
    catalogMessage,
    catalogError
  }: {
    folderPath: string
    personas: ChatAgentInfo[]
    selectedAgent: string | null
    personaDisabled: boolean
    onSelectPersona: (agent: string | null) => void
    catalogMessage: string | null
    catalogError: boolean
  } = $props()

  const nowMs = Date.now()

  const remoteInfo = $derived(splitRemotePath(folderPath))
  const displayPath = $derived(remoteInfo?.path ?? folderPath)
  const folderLabel = $derived(projectName(folderPath))
  const hostLabel = $derived(remoteInfo?.server ?? 'This Machine')
  const gitSummary = $derived(getGitSummary(folderPath))
  const gitChangeCount = $derived(gitChangedCount(gitSummary))

  const personaCards = $derived([
    { name: null, label: 'Default', description: DEFAULT_PERSONA_DESCRIPTION },
    ...personas.map((agent) => ({ name: agent.name, label: agent.name, description: agent.description }))
  ])

  const allContinueItems = $derived.by((): SessionItem[] => {
    const activeWork = getActiveWork()
    const indexed = getSessionIndex(folderPath).snapshot?.sessions ?? []
    return buildSessionItems({
      folderPath,
      activeChats: activeWork.chats,
      activeTerminals: activeWork.terminals,
      openItems: getOpenItems(),
      indexed
    })
      .filter((item) => !item.isArchived)
      .sort((a, b) => {
        if (a.isActive !== b.isActive) return a.isActive ? -1 : 1
        return b.updatedMs - a.updatedMs
      })
  })

  const continueCandidates = $derived.by(() => {
    const selected = getSelectedItem()
    return allContinueItems.filter((item) => item.target.kind !== 'chat' || !isSessionSelected(item, selected))
  })
  const continueItems = $derived(continueCandidates.slice(0, MAX_CONTINUE_ITEMS))
  const defaultShellLabel = $derived(getDefaultShellLabel(folderPath))
  const terminalShortcutKeys = $derived(splitShortcut(getCommandShortcut('new-terminal')))
  const tasks = $derived(getTasksReactive(folderPath))

  function itemPreview(item: SessionItem): string | null {
    if (item.activeStatus?.detail) return item.activeStatus.detail
    if (item.lastMessage) {
      const prefix = item.lastMessage.role === 'user' ? 'You' : 'axo'
      return `${prefix}: ${item.lastMessage.text}`
    }
    return null
  }

  function itemTime(item: SessionItem): string | null {
    if (item.tone === 'working') return 'now'
    return formatRowTime(item.updatedAt, nowMs)
  }
</script>

<div data-slot="chat-empty-stage" class="mx-auto flex w-full max-w-3xl flex-1 flex-col justify-center gap-6 py-8">
  <BlurFade delay={0.04} duration={0.45} offset={8}>
    <header class="flex flex-col gap-3">
      <div class="flex min-w-0 items-baseline gap-2.5">
        <span class="flex min-w-0 items-center gap-2">
          <Icon
            icon={ChevronRightIcon}
            size={20}
            class="shrink-0"
            style="color: {getPathColor(folderPath)}"
            aria-hidden="true"
          />
          <h1 class="truncate text-3xl font-bold text-bright">{folderLabel}</h1>
        </span>
        <span class="min-w-0 truncate font-mono text-sm text-subtle" title={folderPath}>{displayPath}</span>
      </div>

      <div
        class="inline-flex w-fit max-w-full flex-wrap items-stretch divide-x divide-edge overflow-hidden rounded-lg border border-edge bg-surface font-mono text-xs"
      >
        <span class="inline-flex items-center gap-1.5 px-3 py-2 text-muted">
          <Icon icon={remoteInfo ? ServerStack01Icon : ComputerIcon} size={13} class="shrink-0" />
          <span>{hostLabel}</span>
        </span>

        {#if gitSummary?.branch}
          <span class="inline-flex items-center gap-1.5 px-3 py-2 text-fg">
            <Icon icon={GitBranchIcon} size={13} class="shrink-0 text-muted" />
            <span>{gitSummary.branch}</span>
          </span>
        {/if}

        {#if gitChangeCount > 0}
          <Button
            type="button"
            variant="text"
            size="xs"
            class="shrink justify-start gap-1.5 px-3 py-2 font-normal whitespace-normal hover:bg-raised/60"
            onclick={() => openRightPanel('git')}
          >
            <StatusDot tone="waiting" size="sm" />
            <span class="font-medium text-bright">{gitChangeCount}</span>
            <span>Changed</span>
          </Button>
        {/if}
      </div>
    </header>
  </BlurFade>

  {#if personas.length > 0}
    <BlurFade delay={0.08} duration={0.4} offset={8}>
      <section class="flex flex-col gap-2.5">
        <h2 class="m-0 text-xs font-semibold tracking-wide text-muted uppercase">Who should work on this?</h2>
        <div role="radiogroup" aria-label="Persona" class="grid grid-cols-1 gap-3 sm:grid-cols-2">
          {#each personaCards as card (card.label)}
            {@const selected = card.name === selectedAgent}
            <Button
              variant="default"
              role="radio"
              aria-checked={selected}
              disabled={personaDisabled}
              class={cn(
                'relative h-auto flex-col items-start justify-start gap-1 overflow-hidden px-3.5 py-3 text-left font-normal whitespace-normal',
                selected &&
                  'border-accent before:pointer-events-none before:absolute before:inset-0 before:bg-accent-bg hover:border-accent'
              )}
              onclick={() => !selected && onSelectPersona(card.name)}
            >
              <span class="relative flex items-center gap-1.5 text-sm font-semibold text-bright">
                <Icon icon={UserIcon} size={14} class="shrink-0 text-muted" />
                <span>{card.label}</span>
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

  {#if continueItems.length > 0}
    <BlurFade delay={0.12} duration={0.4} offset={8}>
      <section class="flex flex-col gap-2">
        <div class="flex items-center justify-between gap-2">
          <h2 class="m-0 text-xs font-semibold tracking-wide text-muted uppercase">Continue in {folderLabel}</h2>
          <Button
            variant="text"
            size="xs"
            class="px-0 font-mono text-xs text-subtle hover:text-bright"
            onclick={() => setLeftSidebarPinned(true)}
          >
            All {continueCandidates.length} Sessions
          </Button>
        </div>

        <div class="divide-y divide-edge overflow-hidden rounded-xl border border-edge bg-surface/85">
          {#each continueItems as item (item.key)}
            {@const preview = itemPreview(item)}
            {@const time = itemTime(item)}
            <Button
              type="button"
              variant="text"
              class="flex w-full flex-col items-stretch justify-start gap-1 border-solid py-3 text-left text-[length:inherit] font-normal whitespace-normal text-inherit transition-none hover:bg-raised/60 hover:text-inherit"
              onclick={() => void openSessionItem(item.target)}
            >
              <div class="flex w-full min-w-0 items-center gap-2">
                <Icon
                  icon={item.target.kind === 'terminal' ? TerminalIcon : MessagesSquareIcon}
                  size={13}
                  class="shrink-0 text-muted"
                />
                <span class="min-w-0 flex-1 truncate text-sm font-medium text-bright">{item.title}</span>
                {#if item.activeStatus}
                  <span
                    class={cn('inline-flex shrink-0 items-center gap-1.5 font-mono text-xs', statusToneText[item.tone])}
                  >
                    <StatusDot
                      tone={item.tone}
                      size="sm"
                      pulse={item.target.kind === 'chat' && item.tone === 'working'}
                    />
                    <span>{item.activeStatus.label}</span>
                  </span>
                {/if}
                {#if time}
                  <span class="shrink-0 font-mono text-xs text-subtle">{time}</span>
                {/if}
              </div>
              {#if preview}
                <p class="w-full truncate pl-5 font-mono text-xs text-muted">{preview}</p>
              {/if}
            </Button>
          {/each}
        </div>
      </section>
    </BlurFade>
  {/if}

  <BlurFade delay={0.16} duration={0.4} offset={8}>
    <section class="flex flex-col gap-3">
      <div class="flex items-center gap-3">
        <div class="h-px flex-1 bg-edge" aria-hidden="true"></div>
        <span class="font-mono text-xs text-subtle">or start something else</span>
        <div class="h-px flex-1 bg-edge" aria-hidden="true"></div>
      </div>

      <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <MagicCard onclick={() => void startDefaultShell(folderPath)}>
          <div class="flex items-center gap-3 px-4 py-3">
            <Icon icon={TerminalIcon} size={16} class="shrink-0 text-muted" />
            <div class="min-w-0 flex-1">
              <div class="text-sm font-medium text-bright">Terminal</div>
              <div class="truncate font-mono text-xs text-subtle">{defaultShellLabel}</div>
            </div>
            {#if terminalShortcutKeys.length > 0}
              <KbdGroup>
                {#each terminalShortcutKeys as key}
                  <Kbd>{key}</Kbd>
                {/each}
              </KbdGroup>
            {/if}
          </div>
        </MagicCard>

        <MagicCard onclick={() => createUntitledTextTab(folderPath)}>
          <div class="flex items-center gap-3 px-4 py-3">
            <Icon icon={FilePlusCornerIcon} size={16} class="shrink-0 text-muted" />
            <div class="min-w-0 flex-1">
              <div class="text-sm font-medium text-bright">New File</div>
              <div class="truncate font-mono text-xs text-subtle">opens in the split</div>
            </div>
          </div>
        </MagicCard>
      </div>
    </section>
  </BlurFade>

  {#if tasks.length > 0}
    <BlurFade delay={0.2} duration={0.4} offset={8}>
      <section class="flex flex-col gap-2">
        <h2 class="m-0 text-xs font-semibold tracking-wide text-muted uppercase">Tasks</h2>
        <div class="flex flex-wrap items-center gap-2">
          {#each tasks as task (task.id)}
            <Button
              type="button"
              size="sm"
              class="shrink justify-start gap-1.5 bg-surface/90 text-xs font-normal whitespace-normal"
              onclick={() => void openTaskRun(folderPath, task)}
            >
              <NamedIcon name={task.icon} fallback={PlayIcon} size={12} class="text-muted" />
              <span>{task.label}</span>
            </Button>
          {/each}
        </div>
      </section>
    </BlurFade>
  {/if}

  {#if catalogMessage}
    <BlurFade delay={0.22} duration={0.4} offset={8}>
      <Alert.Root variant={catalogError ? 'danger' : 'info'}>
        <Alert.Description>{catalogMessage}</Alert.Description>
      </Alert.Root>
    </BlurFade>
  {/if}
</div>
