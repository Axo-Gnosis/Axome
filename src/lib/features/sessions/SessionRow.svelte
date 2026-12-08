<!--
  @component
  SessionRow — a session in the navigator or Continue list. Includes right-side
  hover peek and right-click
  context menu (Pin/Unpin, Close, Stop, Archive/Unarchive, Copy Session ID).
-->

<script lang="ts">
  import type { HTMLButtonAttributes } from 'svelte/elements'
  import { IconButton } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { StatusDot, statusToneText } from '$lib/components/ui/status-dot'
  import TabBeam from '$lib/components/ui/TabBeam.svelte'
  import {
    ArchiveIcon,
    Cancel01Icon,
    CopyIcon,
    MessagesSquareIcon,
    PinIcon,
    PinOffIcon,
    StopIcon,
    TerminalIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import { modelName } from '$lib/features/chat/format'
  import { notify } from '$lib/features/notifications/state.svelte'
  import {
    archiveSession,
    closeChatSession,
    closeOpenItem,
    closeTerminal,
    pinSession,
    stopTerminal
  } from '$lib/features/workbench/actions.svelte'
  import { getSelectedItem } from '$lib/features/workbench/openItems.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { getPathColor } from '$lib/utils/pathColor'
  import {
    formatSessionTimestamp,
    isSessionOpen,
    isSessionSelected,
    statusOrIdle,
    type ActiveStatusDisplay,
    type SessionItem
  } from './items'
  import { highlightSegments, type HighlightSegment } from './query'
  import { openSessionTarget } from './work.svelte'

  let {
    item,
    variant = 'compact',
    showIdleStatus = false,
    on = 'surface',
    timeLabel = null,
    projectLabel = null,
    needles = [],
    kbdFocused = false,
    rowIndex,
    nowMs = Date.now(),
    offline = false,
    trailing,
    onContextMenuOpenChange
  }: {
    item: SessionItem
    variant?: 'active' | 'compact' | 'search' | 'continue'
    showIdleStatus?: boolean
    on?: 'ground' | 'surface'
    timeLabel?: string | null
    projectLabel?: string | null
    needles?: ReadonlyArray<string>
    kbdFocused?: boolean
    rowIndex?: number
    nowMs?: number
    /** The host is unreachable: show the last known row, dimmed, without live state or actions. */
    offline?: boolean
    /** The hover button, shown when the row can take that action. */
    trailing?: 'close' | 'unpin'
    onContextMenuOpenChange?: (open: boolean) => void
  } = $props()

  const folderPath = $derived(item.target.folderPath)
  const sessionId = $derived(item.target.kind === 'chat' ? item.target.sessionId : null)
  const retainedItem = $derived(item.target.kind === 'chat' && item.target.key !== undefined ? item.target : null)
  const isSelected = $derived(isSessionSelected(item, getSelectedItem()))
  const isOpen = $derived(isSessionOpen(item))
  const activeStatus = $derived(offline ? null : showIdleStatus ? statusOrIdle(item, nowMs) : item.activeStatus)
  const live = $derived(
    !offline && (item.target.kind === 'terminal' ? item.completed === null : item.activeChat !== null)
  )
  const hasPeek = $derived(item.indexed !== null || activeStatus !== null)
  const canPin = $derived(
    !offline && sessionId !== null && !item.isArchived && (item.indexed !== null || item.activeChat !== null)
  )
  const finishedRun = $derived(item.target.kind === 'terminal' && item.completed ? item.target : null)
  const canClose = $derived(retainedItem !== null || (!offline && finishedRun !== null))
  const canStop = $derived(live && (item.target.kind === 'terminal' || sessionId !== null))
  const canArchive = $derived(!offline && item.indexed !== null && sessionId !== null)
  const hasMenuActionsBeforeCopy = $derived(canPin || canClose || canStop || canArchive)

  function openItem(): void {
    if (!offline) openSessionTarget(item.target)
  }

  function closeRow(): void {
    if (retainedItem) void closeOpenItem(retainedItem)
    else if (finishedRun) {
      closeTerminal(finishedRun).catch((error) => notify.error('Close terminal failed', getErrorMessage(error)))
    }
  }

  function togglePin(): void {
    if (sessionId !== null) void pinSession(folderPath, sessionId, !item.isPinned)
  }

  const trailingAction = $derived(
    trailing === 'close' && canClose
      ? { label: `Close ${item.title}`, icon: Cancel01Icon, run: closeRow }
      : trailing === 'unpin' && canPin && item.isPinned
        ? { label: `Unpin ${item.title}`, icon: PinOffIcon, run: togglePin }
        : null
  )

  function stopItem(): void {
    const target = item.target
    if (target.kind === 'terminal') {
      stopTerminal(target).catch((error) => notify.error('Stop terminal failed', getErrorMessage(error)))
    } else if (target.sessionId !== null) {
      void closeChatSession(target.folderPath, target.sessionId)
    }
  }
  const hasContextMenu = $derived(hasMenuActionsBeforeCopy || sessionId !== null)
  const peekUpdated = $derived(formatSessionTimestamp(item.updatedAt, nowMs))
  const titleSegments = $derived(variant === 'search' ? highlightSegments(item.title, needles) : null)
  const lastMsgSegments = $derived(
    item.lastMessage && (variant === 'search' || (variant === 'continue' && !activeStatus?.detail))
      ? highlightSegments(item.lastMessage.text, needles)
      : null
  )
  const beamColor = $derived(isOpen ? getPathColor(folderPath) : undefined)
  const rowLayout = $derived(variant === 'compact' ? 'h-6 items-center gap-1.5' : 'items-start gap-2 py-1.5')
  const triggerBase = 'flex cursor-pointer px-2.5 text-left focus-visible:shadow-focus-ring focus-visible:outline-none'
  const rowClass = $derived(
    cn(
      triggerBase,
      'group/session-row relative isolate w-full overflow-hidden text-sm',
      rowLayout,
      offline && 'cursor-default opacity-55',
      isSelected ? !beamColor && 'bg-raised' : !offline && (on === 'surface' ? 'hover:bg-raised' : 'hover:bg-surface'),
      kbdFocused && 'shadow-[inset_0_0_0_1px_var(--color-accent)]'
    )
  )
  const triggerClass = $derived(trailingAction ? cn(triggerBase, 'min-w-0 flex-1', rowLayout) : rowClass)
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
  {#if item.target.kind === 'chat'}
    <NamedIcon
      name={item.icon}
      fallback={MessagesSquareIcon}
      size={13}
      class={cn('shrink-0 text-accent', variant !== 'compact' && 'mt-0.5')}
    />
  {:else}
    <Icon icon={TerminalIcon} size={13} class={cn('shrink-0 text-muted', variant !== 'compact' && 'mt-0.5')} />
  {/if}
{/snippet}

{#snippet rowContent()}
  {@render leadingIcon()}
  {#if variant === 'compact'}
    <span class={cn('min-w-0 flex-1 truncate text-sm', isSelected ? 'text-bright' : 'text-fg')}>
      {item.title}
    </span>
    {#if live}
      <StatusDot tone={item.tone} label={activeStatus?.label ?? 'Idle'} size="sm" />
    {/if}
    {#if item.completed || timeLabel}
      <span
        class={cn(
          'flex shrink-0 gap-1.5 font-mono text-xs text-subtle',
          trailingAction && 'group-hover/session-row:mr-5 group-has-[:focus-visible]/session-row:mr-5'
        )}
      >
        {#if item.completed}
          {@const code = item.completed.exitCode}
          <span class={statusToneText[item.tone]}>{code === null ? 'Exited' : `Exit ${code}`}</span>
        {/if}
        {timeLabel}
      </span>
    {/if}
  {:else}
    <span
      class={cn(
        'flex min-w-0 flex-1 flex-col gap-0.5',
        trailingAction && !projectLabel && 'group-hover/session-row:pr-5 group-has-[:focus-visible]/session-row:pr-5'
      )}
    >
      <span class="inline-flex max-w-full min-w-0 items-center gap-1.5">
        <span class={cn('min-w-0 truncate text-sm font-medium', isSelected ? 'text-bright' : 'text-fg')}>
          {#if titleSegments}
            {@render highlighted(titleSegments)}
          {:else}
            {item.title}
          {/if}
        </span>
        {#if (variant === 'active' || item.isActive) && item.tone !== 'idle'}
          <StatusDot tone={item.tone} size="sm" pulse={item.target.kind === 'chat' && item.tone === 'working'} />
        {/if}
        {#if variant === 'continue' && activeStatus}
          <span class={cn('shrink-0 text-xs', statusToneText[activeStatus.tone])}>{activeStatus.label}</span>
        {/if}
      </span>
      {#if item.lastMessage && lastMsgSegments}
        <span class="truncate text-xs text-muted">
          <span class="text-subtle">{item.lastMessage.role === 'user' ? 'You:' : 'Agent:'}</span>
          {' '}{@render highlighted(lastMsgSegments)}
        </span>
      {:else if variant === 'continue'}
        {#if activeStatus?.detail}<span class="truncate text-xs text-muted">{activeStatus.detail}</span>{/if}
      {:else if activeStatus || (variant === 'active' && projectLabel)}
        <span class="flex min-w-0 items-center justify-between text-xs text-muted">
          <span class="min-w-0 flex-1 truncate">
            {#if activeStatus}
              {@render activeStatusText(activeStatus)}
            {/if}
          </span>
          {#if variant === 'active' && projectLabel}
            <span
              class={cn(
                'ml-2 shrink-0 font-mono text-2xs text-subtle',
                trailingAction && 'group-hover/session-row:opacity-0 group-has-[:focus-visible]/session-row:opacity-0'
              )}
            >
              {projectLabel}
            </span>
          {/if}
        </span>
      {/if}
      {#if variant === 'search'}
        <span class="flex min-w-0 items-center gap-1 truncate text-2xs text-subtle">
          {#if projectLabel}
            <span class="shrink-0 font-mono text-muted">{projectLabel}</span>
            <span class="shrink-0">·</span>
          {/if}
          <span class="shrink-0">{item.sourceLabel}</span>
          {#if timeLabel}
            <span class="shrink-0">· <span class="font-mono">{timeLabel}</span></span>
          {/if}
          {#if item.isPinned}
            <span class="shrink-0">· pinned</span>
          {/if}
          {#if isOpen}
            <span class="shrink-0">· open</span>
          {/if}
          {#if item.isArchived}
            <span class="shrink-0">· archived</span>
          {/if}
        </span>
      {/if}
    </span>
    {#if variant === 'continue' && timeLabel}
      <span class="shrink-0 font-mono text-xs text-subtle">{timeLabel}</span>
    {/if}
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
    </div>
    {#if activeStatus}
      <p class="text-xs text-muted">
        {@render activeStatusText(activeStatus)}
      </p>
    {/if}
    {#if item.lastMessage}
      <p class="line-clamp-3 text-xs leading-relaxed text-fg">
        <span class="text-subtle">{item.lastMessage.role === 'user' ? 'You:' : 'Agent:'}</span>
        {' '}{item.lastMessage.text}
      </p>
    {/if}
    {#if peekUpdated || isOpen || item.isPinned || item.isArchived}
      <div class="flex items-center justify-between gap-2 border-t border-edge pt-1.5 text-2xs text-subtle">
        <span>{peekUpdated ? `Updated ${peekUpdated}` : isOpen ? 'Open' : ''}</span>
        {#if item.isArchived}
          <span>Archived</span>
        {:else if item.isPinned}
          <span>Pinned</span>
        {:else if isOpen && peekUpdated}
          <span>Open</span>
        {/if}
      </div>
    {/if}
  </div>
{/snippet}

{#snippet selectionChrome()}
  {#if isSelected && beamColor}
    <span
      class="session-selected-wash pointer-events-none absolute inset-0 -z-10"
      style="--row-beam: {beamColor};"
      aria-hidden="true"
    ></span>
    <TabBeam position="left" color={beamColor} />
  {:else if isOpen && beamColor}
    <span
      class="pointer-events-none absolute inset-y-0 left-0 w-[2px] opacity-40 transition-opacity duration-150 group-hover/session-row:opacity-75"
      style="background-color: {beamColor};"
      aria-hidden="true"
    ></span>
  {/if}
{/snippet}

{#snippet rowTrigger(props: HTMLButtonAttributes)}
  <button
    {...props}
    type="button"
    class={triggerClass}
    data-session-row-idx={rowIndex}
    onmousedown={(event) => {
      props.onmousedown?.(event)
      if (retainedItem && event.button === 1) event.preventDefault()
    }}
    onauxclick={(event) => {
      props.onauxclick?.(event)
      if (retainedItem && event.button === 1) {
        event.preventDefault()
        closeRow()
      }
    }}
  >
    {#if !trailingAction}{@render selectionChrome()}{/if}
    {@render rowContent()}
  </button>
{/snippet}

{#snippet triggerWithPeek()}
  {#if hasPeek}
    <Tooltip.Root>
      <Tooltip.Trigger onclick={openItem}>
        {#snippet child({ props })}
          {@render rowTrigger(props)}
        {/snippet}
      </Tooltip.Trigger>
      <Tooltip.Content side="right" sideOffset={6} align="center" class="w-72 bg-raised px-3 py-2.5">
        {@render peekBody()}
      </Tooltip.Content>
    </Tooltip.Root>
  {:else}
    {@render rowTrigger({ onclick: openItem })}
  {/if}
{/snippet}

{#snippet row()}
  {#if trailingAction}
    {@const action = trailingAction}
    <div class={cn(rowClass, 'p-0')}>
      {@render selectionChrome()}
      {@render triggerWithPeek()}
      <IconButton
        ariaLabel={action.label}
        class="absolute top-1/2 right-1.5 hidden -translate-y-1/2 rounded-sm transition-none group-hover/session-row:flex group-has-[:focus-visible]/session-row:flex hover:bg-overlay focus-visible:flex"
        onclick={(event) => {
          event.stopPropagation()
          action.run()
        }}
      >
        <Icon icon={action.icon} size={12} />
      </IconButton>
    </div>
  {:else}
    {@render triggerWithPeek()}
  {/if}
{/snippet}

{#if hasContextMenu}
  <ContextMenu.Root onOpenChange={onContextMenuOpenChange}>
    <ContextMenu.Trigger class="contents">
      {@render row()}
    </ContextMenu.Trigger>

    <ContextMenu.Content>
      {#if canPin}
        <ContextMenu.Item onSelect={togglePin}>
          <Icon icon={item.isPinned ? PinOffIcon : PinIcon} size={14} />
          <span>{item.isPinned ? 'Unpin' : 'Pin'}</span>
        </ContextMenu.Item>
      {/if}
      {#if canClose}
        <ContextMenu.Item onSelect={closeRow}>
          <Icon icon={Cancel01Icon} size={14} />
          <span>Close</span>
        </ContextMenu.Item>
      {/if}
      {#if canStop}
        <ContextMenu.Item onSelect={stopItem}>
          <Icon icon={StopIcon} size={14} />
          <span>Stop</span>
        </ContextMenu.Item>
      {/if}
      {#if canArchive && sessionId}
        {@const id = sessionId}
        <ContextMenu.Item onSelect={() => void archiveSession(folderPath, id, !item.isArchived)}>
          <Icon icon={ArchiveIcon} size={14} />
          <span>{item.isArchived ? 'Unarchive' : 'Archive'}</span>
        </ContextMenu.Item>
      {/if}
      {#if sessionId}
        {@const id = sessionId}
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
  {@render row()}
{/if}

<style>
  /* Right-to-left light spill from the open chat pane in the project's tab-beam color. */
  .session-selected-wash {
    background: linear-gradient(
      270deg,
      color-mix(in srgb, var(--row-beam) 18%, transparent) 0%,
      color-mix(in srgb, var(--row-beam) 8%, transparent) 46%,
      color-mix(in srgb, var(--row-beam) 1.5%, transparent) 100%
    );
    transform-origin: right center;
    animation: session-selected-sweep 240ms cubic-bezier(0.16, 1, 0.3, 1);
  }

  @keyframes session-selected-sweep {
    from {
      opacity: 0;
      transform: scaleX(0.35);
    }
    to {
      opacity: 1;
      transform: scaleX(1);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .session-selected-wash {
      animation: none;
    }
  }
</style>
