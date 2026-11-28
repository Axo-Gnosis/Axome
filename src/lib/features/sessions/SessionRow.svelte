<!--
  @component
  SessionRow — one session in the unified Sessions sidebar, rendered in
  `active` (two-line status), `compact` (one-line timeline), or `search`
  (highlighted snippet) layout. Includes right-side hover peek and right-click
  context menu (Open With, Stop, Close Tab, Archive/Unarchive, Copy Session ID).
-->

<script lang="ts">
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { StatusDot, statusToneText } from '$lib/components/ui/status-dot'
  import { ArchiveIcon, CopyIcon, MessagesSquareIcon, StopIcon, TerminalIcon, XIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import HarnessIcon from '$lib/features/sessions/harnesses/HarnessIcon.svelte'
  import { launchLabel } from '$lib/features/sessions/harnesses/catalog'
  import { modelName } from '$lib/features/chat/format'
  import { canCloseTab, canStopTab, closeTabWithChecks, stopTab } from '$lib/features/workbench/tabActions.svelte'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { formatSessionTimestamp, type ActiveStatusDisplay, type SessionItem } from './items'
  import { highlightSegments, type HighlightSegment } from './query'
  import { archiveSessionItem, openSessionItem } from './service.svelte'

  let {
    folderPath,
    item,
    variant = 'compact',
    timeLabel = null,
    needles = [],
    kbdFocused = false,
    rowIndex,
    nowMs = Date.now()
  }: {
    folderPath: string
    item: SessionItem
    variant?: 'active' | 'compact' | 'search'
    timeLabel?: string | null
    needles?: ReadonlyArray<string>
    kbdFocused?: boolean
    rowIndex?: number
    nowMs?: number
  } = $props()

  const hasPeek = $derived(item.indexed !== null || item.activeStatus !== null)
  const canStop = $derived(item.tab !== null && canStopTab(item.tab))
  const canClose = $derived(item.tab !== null && canCloseTab(item.tab))
  const canArchive = $derived(item.indexed !== null && item.sessionId !== null)
  const hasOpenWith = $derived(
    item.kind === 'harness' && item.indexed !== null && item.tab === null && item.presets.length > 1
  )
  const hasMenuActionsBeforeCopy = $derived(hasOpenWith || canStop || canClose || canArchive)
  const hasContextMenu = $derived(hasMenuActionsBeforeCopy || item.sessionId !== null)
  const peekUpdated = $derived(formatSessionTimestamp(item.updatedAt, nowMs))
  const titleSegments = $derived(variant === 'search' ? highlightSegments(item.title, needles) : null)
  const lastMsgSegments = $derived(
    variant === 'search' && item.lastMessage ? highlightSegments(item.lastMessage.text, needles) : null
  )
  const openBarClass = $derived(
    item.isOpen
      ? cn(
          "before:pointer-events-none before:absolute before:left-0 before:w-0.5 before:rounded-r-sm before:content-['']",
          variant === 'compact' ? 'before:top-1 before:bottom-1' : 'before:top-1.5 before:bottom-1.5',
          item.isActiveTab ? 'before:bg-accent' : 'before:bg-edge-strong'
        )
      : ''
  )
  const rowClass = $derived(
    cn(
      'relative flex w-full cursor-pointer px-2.5 text-left text-sm focus-visible:shadow-focus-ring focus-visible:outline-none',
      variant === 'compact' ? 'h-6 items-center gap-1.5' : 'items-start gap-1.5 py-1.5',
      item.isActiveTab ? 'bg-raised' : 'hover:bg-surface',
      kbdFocused && 'shadow-[inset_0_0_0_1px_var(--color-accent)]',
      openBarClass
    )
  )
</script>

{#snippet highlighted(segments: HighlightSegment[])}
  {#each segments as seg, i (i)}
    {#if seg.match}<mark class="rounded-xs bg-accent/25 px-px text-bright">{seg.text}</mark>{:else}{seg.text}{/if}
  {/each}
{/snippet}

{#snippet activeStatusText(status: ActiveStatusDisplay)}
  <span class={statusToneText[status.tone]}>{status.label}</span>{#if status.detail}<span class="text-subtle">
      ·
    </span><span>{status.detail}</span>{/if}
{/snippet}

{#snippet leadingIcon()}
  {#if item.kind === 'axo'}
    <Icon icon={MessagesSquareIcon} size={12} class={cn('shrink-0 text-accent', variant !== 'compact' && 'mt-0.5')} />
  {:else if item.kind === 'shell'}
    <Icon icon={TerminalIcon} size={12} class={cn('shrink-0 text-muted', variant !== 'compact' && 'mt-0.5')} />
  {:else if item.icon}
    <HarnessIcon icon={item.icon} size={12} class={cn('shrink-0', variant !== 'compact' && 'mt-0.5')} />
  {/if}
{/snippet}

{#snippet rowContent()}
  {@render leadingIcon()}
  {#if variant === 'compact'}
    <span class={cn('min-w-0 flex-1 truncate', item.isActiveTab ? 'text-bright' : 'text-fg')}>
      {item.title}
    </span>
    {#if timeLabel}
      <span class="shrink-0 font-mono text-2xs text-subtle">{timeLabel}</span>
    {/if}
  {:else}
    <span class="flex min-w-0 flex-1 flex-col gap-0.5">
      <span class="flex items-center gap-1.5">
        <span class={cn('min-w-0 flex-1 truncate', item.isActiveTab ? 'text-bright' : 'text-fg')}>
          {#if titleSegments}
            {@render highlighted(titleSegments)}
          {:else}
            {item.title}
          {/if}
        </span>
        {#if variant === 'active' || item.isActive}
          <StatusDot tone={item.tone} size="sm" pulse={item.kind === 'axo' && item.tone === 'working'} />
        {/if}
      </span>
      {#if item.lastMessage && lastMsgSegments}
        <span class="truncate text-xs text-muted">
          <span class="text-subtle">{item.lastMessage.role === 'user' ? 'You:' : 'Agent:'}</span>
          {' '}{@render highlighted(lastMsgSegments)}
        </span>
      {:else if item.activeStatus}
        <span class="truncate text-xs text-muted">
          {@render activeStatusText(item.activeStatus)}
        </span>
      {/if}
      {#if variant === 'search'}
        <span class="flex min-w-0 items-center gap-1 truncate text-2xs text-subtle">
          <span class="shrink-0">{item.sourceLabel}</span>
          {#if timeLabel}
            <span class="shrink-0">· <span class="font-mono">{timeLabel}</span></span>
          {/if}
          {#if item.isOpen}
            <span class="shrink-0">· open</span>
          {/if}
          {#if item.isArchived}
            <span class="shrink-0">· archived</span>
          {/if}
        </span>
      {/if}
    </span>
  {/if}
{/snippet}

{#snippet peekBody()}
  <div class="flex flex-col gap-1.5">
    <p class="text-sm leading-snug font-semibold text-bright">{item.title}</p>
    <div class="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-2xs text-subtle">
      <span>{item.sourceLabel}</span>
      {#if item.messageCount !== null}
        <span>· {item.messageCount} {item.messageCount === 1 ? 'message' : 'messages'}</span>
      {/if}
      {#if item.model}
        <span>· {modelName(item.model)}</span>
      {/if}
      {#if item.gitBranch}
        <span>· <span class="font-mono text-muted">{item.gitBranch}</span></span>
      {/if}
    </div>
    {#if item.activeStatus}
      <p class="text-xs text-muted">
        {@render activeStatusText(item.activeStatus)}
      </p>
    {/if}
    {#if item.lastMessage}
      <p class="line-clamp-3 text-xs leading-relaxed text-fg">
        <span class="text-subtle">{item.lastMessage.role === 'user' ? 'You:' : 'Agent:'}</span>
        {' '}{item.lastMessage.text}
      </p>
    {/if}
    {#if peekUpdated || item.isOpen || item.isArchived}
      <div class="flex items-center justify-between gap-2 border-t border-edge pt-1.5 text-2xs text-subtle">
        <span>{peekUpdated ? `Updated ${peekUpdated}` : item.isOpen ? 'Open in tab' : ''}</span>
        {#if item.isArchived}
          <span>Archived</span>
        {:else if item.isOpen && peekUpdated}
          <span>Open</span>
        {/if}
      </div>
    {/if}
  </div>
{/snippet}

{#snippet rowTrigger()}
  {#if hasPeek}
    <Tooltip.Root>
      <Tooltip.Trigger
        type="button"
        class={rowClass}
        data-session-row-idx={rowIndex}
        onclick={() => openSessionItem(folderPath, item)}
      >
        {@render rowContent()}
      </Tooltip.Trigger>
      <Tooltip.Content side="right" sideOffset={6} align="center" class="w-72 bg-raised px-3 py-2.5">
        {@render peekBody()}
      </Tooltip.Content>
    </Tooltip.Root>
  {:else}
    <button
      type="button"
      class={rowClass}
      data-session-row-idx={rowIndex}
      onclick={() => openSessionItem(folderPath, item)}
    >
      {@render rowContent()}
    </button>
  {/if}
{/snippet}

{#if hasContextMenu}
  <ContextMenu.Root>
    <ContextMenu.Trigger class="contents">
      {@render rowTrigger()}
    </ContextMenu.Trigger>

    <ContextMenu.Content>
      {#if hasOpenWith && item.indexed}
        <ContextMenu.Sub>
          <ContextMenu.SubTrigger>Open With</ContextMenu.SubTrigger>
          <ContextMenu.SubContent>
            {#each item.presets as choice (choice ?? '')}
              <ContextMenu.Item onSelect={() => openSessionItem(folderPath, item, choice)}>
                {#if item.icon}<HarnessIcon icon={item.icon} size={14} />{/if}
                <span>{launchLabel(item.sourceLabel, choice)}</span>
              </ContextMenu.Item>
            {/each}
          </ContextMenu.SubContent>
        </ContextMenu.Sub>
      {/if}
      {#if canStop && item.tab}
        {@const tab = item.tab}
        <ContextMenu.Item onSelect={() => void stopTab(tab)}>
          <Icon icon={StopIcon} size={14} />
          <span>Stop</span>
        </ContextMenu.Item>
      {/if}
      {#if canClose && item.tab}
        {@const tabId = item.tab.id}
        <ContextMenu.Item onSelect={() => void closeTabWithChecks(tabId)}>
          <Icon icon={XIcon} size={14} />
          <span>Close Tab</span>
        </ContextMenu.Item>
      {/if}
      {#if canArchive}
        <ContextMenu.Item onSelect={() => void archiveSessionItem(folderPath, item, !item.isArchived)}>
          <Icon icon={ArchiveIcon} size={14} />
          <span>{item.isArchived ? 'Unarchive' : 'Archive'}</span>
        </ContextMenu.Item>
      {/if}
      {#if item.sessionId}
        {@const id = item.sessionId}
        {#if hasMenuActionsBeforeCopy}
          <ContextMenu.Separator />
        {/if}
        <ContextMenu.Item onSelect={() => void copyToClipboard(id, 'Copy session ID failed')}>
          <Icon icon={CopyIcon} size={14} />
          <span>Copy Session ID</span>
        </ContextMenu.Item>
      {/if}
    </ContextMenu.Content>
  </ContextMenu.Root>
{:else}
  {@render rowTrigger()}
{/if}
