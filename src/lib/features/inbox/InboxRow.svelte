<script lang="ts">
  import { onDestroy } from 'svelte'
  import { IconButton } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { CheckIcon, CopyIcon, FolderOpenIcon, StopIcon, UndoIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { modelName } from '$lib/features/chat/format'
  import { displayLocation } from '$lib/features/machines/state.svelte'
  import { getActivePolarity } from '$lib/features/theme/state.svelte'
  import { markChatDone, reopenChat, stopChat } from '$lib/features/workbench/actions.svelte'
  import { moveChatFrom } from '$lib/features/workbench/destination'
  import { openChat } from '$lib/features/workbench/state.svelte'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { getPathColor } from '$lib/utils/pathColor'
  import InboxRowContent from './InboxRowContent.svelte'
  import { chatActions, formatRowTime, type InboxItem } from './items'
  import { describeRow, rowNeedsSecondLine, statusText } from './presentation'

  let {
    item,
    nowMs,
    searching,
    branch = null,
    needles = [],
    kbdFocused = false,
    onRemove,
    onContextMenuOpenChange
  }: {
    item: InboxItem
    searching: boolean
    branch?: string | null
    nowMs: number
    needles?: readonly string[]
    kbdFocused?: boolean
    onRemove: (menuOpen: boolean) => void
    onContextMenuOpenChange: (open: boolean) => void
  } = $props()

  const busy = $derived(item.summary.tone !== 'idle')
  const can = $derived(chatActions({ done: item.done, tone: item.summary.tone, offline: item.offline }))
  const timestamp = $derived(formatRowTime(item.updatedAt, nowMs, 'tooltip'))
  const reason = $derived(describeRow(item))
  const status = $derived(statusText(item, reason))
  const location = $derived(displayLocation(item.folderPath))
  const pathColor = $derived(getPathColor(item.folderPath, getActivePolarity()))
  const singleLine = $derived(!searching && !rowNeedsSecondLine(item, reason, branch))
  const hasQuickAction = $derived(can.canStop || can.canFinish)
  const action = $derived(busy ? { label: 'Stop', icon: StopIcon } : { label: 'Done', icon: CheckIcon })

  function finish() {
    if (can.canStop) void stopChat(item.folderPath, item.sessionId)
    else if (can.canFinish) void markChatDone(item.folderPath, item.sessionId)
  }

  function handleMouseDown(event: MouseEvent) {
    if (event.button === 1 && hasQuickAction) event.preventDefault()
  }

  function handleAuxClick(event: MouseEvent) {
    if (event.button === 1 && hasQuickAction) {
      event.preventDefault()
      finish()
    }
  }

  let rowEl = $state<HTMLElement | null>(null)
  let menuOpen = false
  function trackMenu(open: boolean) {
    if (menuOpen === open) return
    menuOpen = open
    onContextMenuOpenChange(open)
  }
  onDestroy(() => {
    onRemove(menuOpen)
    trackMenu(false)
  })
</script>

{#snippet actions()}
  <IconButton class="hover:bg-fg/10" tooltip={action.label} onclick={finish}>
    <Icon icon={action.icon} size={12} />
  </IconButton>
{/snippet}

<ContextMenu.Root onOpenChange={trackMenu}>
  <ContextMenu.Trigger class="contents" disabled={item.offline}>
    <Tooltip.Root>
      <Tooltip.Trigger onclick={() => void openChat(item)}>
        {#snippet child({ props })}
          <SidebarRow
            bind:ref={rowEl}
            {...props}
            on="surface"
            divider={false}
            actionPlacement={singleLine ? undefined : 'top-end'}
            class={cn(
              singleLine &&
                hasQuickAction &&
                'pe-2.5 group-hover/sidebar-row:pe-1 group-has-[:focus-visible]/sidebar-row:pe-1',
              item.selected && 'sidebar-current hover:bg-transparent',
              singleLine ? 'h-7' : 'h-auto py-1.5',
              kbdFocused && 'shadow-focus-ring'
            )}
            style="--path-color: {pathColor}"
            aria-label={`${item.title} · ${location} · ${status}`}
            data-nav-key={`chat:${item.key}`}
            disabled={item.offline}
            aria-current={item.selected || undefined}
            onmousedown={handleMouseDown}
            onauxclick={handleAuxClick}
            actions={hasQuickAction ? actions : undefined}
          >
            <InboxRowContent
              {item}
              {searching}
              {branch}
              {reason}
              {needles}
              {nowMs}
              {singleLine}
              hasAction={hasQuickAction}
            />
          </SidebarRow>
        {/snippet}
      </Tooltip.Trigger>
      <Tooltip.Content side="right" sideOffset={6} customAnchor={rowEl} class="flex w-72 flex-col gap-1.5 px-3 py-2.5">
        <p class="font-semibold text-bright">{item.title}</p>
        <p class="font-mono text-xs break-all text-muted">
          {[location, branch].filter(Boolean).join(' · ')}
        </p>
        <p class="text-xs text-muted">
          {[
            status,
            item.model && modelName(item.model),
            item.messageCount !== null && `${item.messageCount} ${item.messageCount === 1 ? 'message' : 'messages'}`
          ]
            .filter(Boolean)
            .join(' · ')}
        </p>
        {#if reason.detail}
          <p class="text-xs wrap-anywhere text-fg">{reason.kind === 'reply' ? 'Agent: ' : ''}{reason.detail}</p>
        {/if}
        {#if item.lastMessage && item.lastMessage.text !== reason.detail}
          <p class="line-clamp-3 text-xs leading-relaxed text-fg">
            {item.lastMessage.role === 'user' ? 'You' : 'Agent'}: {item.lastMessage.text}
          </p>
        {/if}
        {#if timestamp}<span class="font-mono text-2xs text-subtle">Updated {timestamp}</span>{/if}
      </Tooltip.Content>
    </Tooltip.Root>
  </ContextMenu.Trigger>
  <ContextMenu.Content>
    {#if item.done}
      <ContextMenu.Item disabled={!can.canReopen} onSelect={() => void reopenChat(item.folderPath, item.sessionId)}>
        <Icon icon={UndoIcon} size={14} /> Reopen
      </ContextMenu.Item>
    {:else}
      <ContextMenu.Item disabled={!can.canStop && !can.canFinish} onSelect={finish}>
        <Icon icon={action.icon} size={14} />
        {action.label}
      </ContextMenu.Item>
    {/if}
    <ContextMenu.Separator />
    <ContextMenu.Item disabled={!can.canMove} onSelect={() => moveChatFrom(item)}>
      <Icon icon={FolderOpenIcon} size={14} /> Move…
    </ContextMenu.Item>
    <ContextMenu.Separator />
    <ContextMenu.Item
      disabled={item.offline}
      onSelect={() => void copyToClipboard(item.sessionId, 'Copy session ID failed')}
    >
      <Icon icon={CopyIcon} size={14} /> Copy Session ID
    </ContextMenu.Item>
  </ContextMenu.Content>
</ContextMenu.Root>
