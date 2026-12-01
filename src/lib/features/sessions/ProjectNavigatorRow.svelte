<!--
  @component
  A saved project in the navigator. Collapsed it counts live work not open here;
  expanded it lists live work and finished runs on a darker band, then past chats.
-->
<script lang="ts">
  import { untrack } from 'svelte'
  import { backend } from '$lib/api/backend'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { SidebarNote, SidebarRow, sidebarSlide } from '$lib/components/ui/sidebar-row'
  import { describeTerminal } from '$lib/features/active-work/projection'
  import { canObserveActiveWork, getActiveWorkSnapshot } from '$lib/features/active-work/state.svelte'
  import { getGitSummary, gitChangedCount } from '$lib/features/git/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { projectName, removeSavedProject } from '$lib/features/projects/state.svelte'
  import { startDefaultShell, startShell } from '$lib/features/shells/service.svelte'
  import { openTaskRun } from '$lib/features/tasks/service.svelte'
  import { closeTerminal, newChat } from '$lib/features/workbench/actions.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import type { CompletedTerminalItem, ProjectMenuConfig } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { splitRemotePath } from '$lib/utils/paths'
  import {
    CopyIcon,
    Delete02Icon,
    GitBranchIcon,
    MessagesSquareIcon,
    MoreHorizontalIcon,
    RefreshCwIcon,
    ServerIcon,
    TerminalIcon
  } from '@hugeicons/core-free-icons'
  import { formatElapsed, formatRowTime, projectLiveCounts, projectSessionBands, type SessionItem } from './items'
  import { getProjectDetails, refreshCompletedRuns, refreshProjectGit } from './projectDetails.svelte'
  import { sessionHistoryAvailability } from './query'
  import SessionRow from './SessionRow.svelte'
  import { getSessionIndex } from './state.svelte'
  import { getSessionWorkByFolder, isProjectHostConnected, reconnectProjectHost } from './work.svelte'

  let {
    folder,
    focused,
    expanded,
    visibleLimit,
    nowMs,
    getItems,
    onToggle,
    onShowOlder,
    onContextMenuOpenChange
  }: {
    folder: string
    focused: boolean
    expanded: boolean
    visibleLimit: number
    nowMs: number
    getItems: (folder: string) => SessionItem[]
    onToggle: () => void
    onShowOlder: () => void
    onContextMenuOpenChange: (open: boolean) => void
  } = $props()

  const remote = $derived(splitRemotePath(folder))
  const connected = $derived(isProjectHostConnected(folder))
  const counts = $derived(
    projectLiveCounts(getSessionWorkByFolder().forFolder(folder), connected && canObserveActiveWork(folder))
  )
  const details = $derived(getProjectDetails(folder))
  // Read only by the expanded region, which stays mounted while it slides shut.
  const bands = $derived(projectSessionBands(getItems(folder), details.completed))
  const summary = $derived(getGitSummary(folder))
  const git = $derived(
    summary ? { is_repo: summary.is_repo, branch: summary.branch, changed: gitChangedCount(summary) } : details.git
  )
  const history = $derived(sessionHistoryAvailability(getSessionIndex(folder), connected))
  let config = $state.raw<ProjectMenuConfig | null>(null)
  let reconnecting = $state(false)

  // Finished runs change with the host's active work, which refreshes on every ActiveWorkChanged.
  $effect(() => {
    if (!expanded || !connected) return
    getActiveWorkSnapshot(folder)
    untrack(() => void refreshCompletedRuns(folder))
  })

  $effect(() => {
    if (expanded && connected && !summary) untrack(() => void refreshProjectGit(folder))
  })

  function rowTime(item: SessionItem): string | null {
    if (item.completed) return formatElapsed(nowMs - item.completed.finishedAt)
    if (!connected) return null
    if (item.terminalStartedAt !== null) return formatElapsed(nowMs - item.terminalStartedAt)
    return formatRowTime(item.updatedAt, nowMs)
  }

  function closeRun(run: CompletedTerminalItem): void {
    closeTerminal(describeTerminal(run)).catch((error) => notify.error('Close terminal failed', getErrorMessage(error)))
  }

  async function reconnect(): Promise<void> {
    if (reconnecting) return
    reconnecting = true
    try {
      await reconnectProjectHost(folder)
    } catch (error) {
      notify.error('Reconnect failed', getErrorMessage(error))
    } finally {
      reconnecting = false
    }
  }

  async function changeMenu(open: boolean): Promise<void> {
    onContextMenuOpenChange(open)
    if (!open || !connected) return
    try {
      config = await backend.projects.menuConfig(folder)
    } catch {
      // The menu keeps its fixed entries.
    }
  }
</script>

{#snippet projectChildren()}
  <div class="flex border-b border-edge/60 px-1 py-0.5">
    {#if connected}
      <SidebarRow
        density="compact"
        tone="muted"
        on="surface"
        divider={false}
        class="flex-1 justify-center rounded-sm"
        onclick={() => void newChat(folder)}
      >
        <Icon icon={MessagesSquareIcon} size={12} /> New chat
      </SidebarRow>
      <span class="my-1 w-px bg-edge/80"></span>
      <SidebarRow
        density="compact"
        tone="muted"
        on="surface"
        divider={false}
        class="flex-1 justify-center rounded-sm"
        onclick={() => void startDefaultShell(folder)}
      >
        <Icon icon={TerminalIcon} size={12} /> New terminal
      </SidebarRow>
    {:else}
      <SidebarRow
        density="compact"
        tone="muted"
        on="surface"
        divider={false}
        class="justify-center rounded-sm"
        disabled={reconnecting}
        onclick={() => void reconnect()}
      >
        <Icon icon={RefreshCwIcon} size={12} />
        {reconnecting ? 'Reconnecting…' : 'Reconnect'}
      </SidebarRow>
    {/if}
  </div>
  {#if bands.live.length || bands.finished.length}
    <div class="border-b border-edge/60 bg-ground/55 py-0.5">
      {#each bands.live as item (item.key)}
        <SessionRow {item} offline={!connected} timeLabel={rowTime(item)} {onContextMenuOpenChange} {nowMs} />
      {/each}
      {#each bands.finished as item (item.key)}
        {@const run = item.completed}
        <SessionRow
          {item}
          offline={!connected}
          timeLabel={rowTime(item)}
          onClose={connected && run ? () => closeRun(run) : undefined}
          {onContextMenuOpenChange}
          {nowMs}
        />
      {/each}
    </div>
  {/if}
  <div class="py-0.5">
    {#each bands.past.slice(0, visibleLimit) as item (item.key)}
      <SessionRow {item} timeLabel={formatRowTime(item.updatedAt, nowMs)} {onContextMenuOpenChange} {nowMs} />
    {/each}
    {#if bands.past.length > visibleLimit}
      <SidebarRow density="compact" tone="muted" on="surface" divider={false} onclick={onShowOlder}>
        <Icon icon={MoreHorizontalIcon} size={12} class="shrink-0" />
        <span class="font-mono text-xs">Show more ({bands.past.length - visibleLimit} older)</span>
      </SidebarRow>
    {/if}
    {#if connected && history !== 'ready'}
      <div role="status">
        <SidebarNote>
          {history === 'pending' ? 'Loading session history…' : 'Session history is unavailable'}
        </SidebarNote>
      </div>
    {/if}
  </div>
{/snippet}

{#snippet countChip(icon: typeof TerminalIcon, count: number, title: string)}
  <span class="flex shrink-0 items-center gap-1 font-mono text-2xs text-muted" {title}>
    <Icon {icon} size={11} />{count}
  </span>
{/snippet}

<ContextMenu.Root onOpenChange={(open) => void changeMenu(open)}>
  <ContextMenu.Trigger class="contents">
    <SidebarRow
      behavior="disclosure"
      on="surface"
      divider={false}
      pressed={focused || expanded}
      {expanded}
      class="h-auto min-h-7 py-1"
      content={projectChildren}
      data-session-project={folder}
      onclick={onToggle}
      title={folder}
    >
      <span class="flex min-w-0 flex-1 flex-col">
        <span class="flex min-w-0 items-center gap-1.5">
          {#if remote}<Icon icon={ServerIcon} size={12} class="shrink-0 text-muted" />{/if}
          <span class={cn('min-w-0 flex-1 truncate font-medium', focused ? 'text-bright' : 'text-fg')}>
            {projectName(folder)}
          </span>
        </span>
        {#if expanded}
          <span
            transition:sidebarSlide
            class="flex min-w-0 items-center gap-1.5 pt-0.5 pb-0.5 font-mono text-2xs whitespace-nowrap text-subtle"
          >
            <span class="min-w-0 truncate">{remote ? `${remote.server}:${remote.path}` : folder}</span>
            {#if git?.is_repo}
              <span>·</span>
              <span class="flex shrink-0 items-center gap-0.5 text-muted">
                <Icon icon={GitBranchIcon} size={10} />{git.branch ?? 'detached'}
              </span>
            {/if}
            {#if !connected}
              <span>·</span><span class="shrink-0 text-danger">offline</span>
            {:else if git?.changed}
              <span>·</span><span class="shrink-0 text-warning">+{git.changed}</span>
            {/if}
          </span>
        {/if}
      </span>
      {#if !expanded && counts.chats}
        {@render countChip(MessagesSquareIcon, counts.chats, `${counts.chats} live chats not in Open`)}
      {/if}
      {#if !expanded && counts.terminals}
        {@render countChip(TerminalIcon, counts.terminals, `${counts.terminals} running terminals`)}
      {/if}
      <DisclosureChevron open={expanded} size={12} class="shrink-0 text-muted" />
    </SidebarRow>
  </ContextMenu.Trigger>
  <ContextMenu.Content>
    {#if connected}
      <ContextMenu.Item onSelect={() => void newChat(folder)}>
        <Icon icon={MessagesSquareIcon} size={14} /> New Chat
      </ContextMenu.Item>
      <ContextMenu.Item onSelect={() => void startDefaultShell(folder)}>
        <Icon icon={TerminalIcon} size={14} /> New Terminal
      </ContextMenu.Item>
      {#each config?.shells.presets ?? [] as preset (preset.name)}
        <ContextMenu.Item onSelect={() => void startShell(folder, preset.name)}>
          <Icon icon={TerminalIcon} size={14} /> New Terminal · {preset.name}
        </ContextMenu.Item>
      {/each}
      {#if config?.tasks.length}
        <ContextMenu.Separator />
        {#each config.tasks as task (task.id)}
          <ContextMenu.Item onSelect={() => void openTaskRun(folder, task)}>
            <NamedIcon name={task.icon} fallback={TerminalIcon} size={14} />
            {task.label}
          </ContextMenu.Item>
        {/each}
      {/if}
    {:else}
      <ContextMenu.Item disabled={reconnecting} onSelect={() => void reconnect()}>
        <Icon icon={RefreshCwIcon} size={14} /> Reconnect
      </ContextMenu.Item>
    {/if}
    <ContextMenu.Separator />
    <ContextMenu.Item onSelect={() => void copyToClipboard(folder, 'Copy path failed')}>
      <Icon icon={CopyIcon} size={14} /> Copy Path
    </ContextMenu.Item>
    <ContextMenu.Item destructive onSelect={() => void removeSavedProject(folder)}>
      <Icon icon={Delete02Icon} size={14} /> Remove Project
    </ContextMenu.Item>
  </ContextMenu.Content>
</ContextMenu.Root>
