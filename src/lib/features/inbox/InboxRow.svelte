<script lang="ts" module>
  export const rowHeight = { active: 43, compact: 24 }
</script>

<script lang="ts">
  import { onDestroy } from 'svelte'
  import { IconButton } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { SidebarRow } from '$lib/components/ui/sidebar-row'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import {
    CheckIcon,
    CopyIcon,
    MessagesSquareIcon,
    PinIcon,
    PinOffIcon,
    StopIcon,
    UndoIcon,
    FolderOpenIcon,
    GitBranchIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import { modelName } from '$lib/features/chat/format'
  import { displayLocation } from '$lib/features/machines/state.svelte'
  import { markChatDone, pinChat, reopenChat, stopChat } from '$lib/features/workbench/actions.svelte'
  import { openChat } from '$lib/features/workbench/state.svelte'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { showCopyChatDialog } from './copy.svelte'
  import { chatActions, formatRowTime, formatSessionTimestamp, needsAttention, type InboxItem } from './items'
  import { highlightSegments } from './query'

  let {
    item,
    variant,
    needles = [],
    kbdFocused = false,
    onRemove,
    onContextMenuOpenChange
  }: {
    item: InboxItem
    variant: 'active' | 'compact' | 'search'
    needles?: readonly string[]
    kbdFocused?: boolean
    onRemove: (menuOpen: boolean) => void
    onContextMenuOpenChange: (open: boolean) => void
  } = $props()

  const busy = $derived(item.tone !== 'idle')
  const can = $derived(chatActions(item))
  const compact = $derived(variant === 'compact')
  const timestamp = $derived(formatSessionTimestamp(item.updatedAt))
  const time = $derived(variant === 'search' ? timestamp : formatRowTime(item.updatedAt))
  const tone = $derived(needsAttention(item) ? 'waiting' : item.tone)
  const status = $derived(
    item.offline ? 'Offline' : item.done ? 'Done' : tone === 'waiting' ? 'Needs You' : busy ? 'Working' : 'Idle'
  )
  const pin = $derived(item.pinned ? { label: 'Unpin', icon: PinOffIcon } : { label: 'Pin', icon: PinIcon })
  const action = $derived(busy ? { label: 'Stop', icon: StopIcon } : { label: 'Done', icon: CheckIcon })

  function togglePin() {
    void pinChat(item.folderPath, item.sessionId, !item.pinned)
  }

  function finish() {
    if (can.canStop) void stopChat(item.folderPath, item.sessionId)
    else if (can.canFinish) void markChatDone(item.folderPath, item.sessionId)
  }

  let menuOpen = false
  function trackMenu(open: boolean) {
    if (menuOpen === open) return
    menuOpen = open
    onContextMenuOpenChange(open)
  }
  // A live status change can move this row out of its section while its menu is open.
  onDestroy(() => {
    onRemove(menuOpen)
    trackMenu(false)
  })
</script>

{#snippet highlighted(text: string)}
  {#each highlightSegments(text, needles) as seg, i (i)}
    {#if seg.match}<mark class="bg-accent/25 text-bright">{seg.text}</mark>{:else}{seg.text}{/if}
  {/each}
{/snippet}

{#snippet actions()}
  <IconButton tooltip={action.label} onclick={finish}><Icon icon={action.icon} size={12} /></IconButton>
  <IconButton tooltip={pin.label} onclick={togglePin}><Icon icon={pin.icon} size={12} /></IconButton>
{/snippet}

<ContextMenu.Root onOpenChange={trackMenu}>
  <ContextMenu.Trigger class="contents" disabled={item.offline}>
    <Tooltip.Root>
      <Tooltip.Trigger onclick={() => void openChat(item)}>
        {#snippet child({ props })}
          <SidebarRow
            {...props}
            on="surface"
            divider={false}
            density={compact ? 'compact' : 'normal'}
            class={cn(
              variant === 'search' && 'h-auto py-1.5',
              item.offline && 'opacity-50',
              item.selected && 'bg-accent-bg hover:bg-accent-bg',
              kbdFocused && 'shadow-focus-ring'
            )}
            style={variant === 'search' ? undefined : `height: ${rowHeight[variant]}px`}
            data-inbox-key={item.key}
            disabled={item.offline}
            aria-current={item.selected}
            actions={can.canStop || can.canFinish ? actions : undefined}
          >
            <NamedIcon name={item.icon} fallback={MessagesSquareIcon} size={13} class="shrink-0 text-muted" />
            <span class="flex min-w-0 flex-1 flex-col gap-0.5">
              <span class="flex items-center gap-1.5">
                <span class={cn('min-w-0 truncate', item.selected ? 'text-bright' : 'text-fg')}
                  >{@render highlighted(item.title)}</span
                >
                <StatusDot tone={item.offline ? 'idle' : tone} size="sm" label={status} />
                {#if variant === 'search' && (item.done || item.pinned)}
                  <span class="text-xs text-muted">{item.done ? 'Done' : 'Pinned'}</span>
                {/if}
              </span>
              {#if variant === 'search' && item.lastMessage}
                <span class="truncate text-xs text-muted">{@render highlighted(item.lastMessage.text)}</span>
              {/if}
              {#if !compact}<span class="truncate font-mono text-xs text-muted">{item.location}</span>{/if}
            </span>
            {#if compact}<span class="max-w-1/3 truncate font-mono text-xs text-muted">{item.location}</span>{/if}
            <span class="shrink-0 font-mono text-xs text-subtle">{time ?? ''}</span>
          </SidebarRow>
        {/snippet}
      </Tooltip.Trigger>
      <Tooltip.Content side="right" sideOffset={6} class="flex w-72 flex-col gap-1.5 px-3 py-2.5">
        <p class="font-semibold text-bright">{item.title}</p>
        <p class="font-mono text-xs break-all text-muted">{displayLocation(item.folderPath)}</p>
        <p class="text-xs text-muted">
          {status}{#if item.model}
            · {modelName(item.model)}{/if}
          {#if item.messageCount !== null}
            · {item.messageCount} {item.messageCount === 1 ? 'message' : 'messages'}{/if}
        </p>
        {#if item.lastMessage}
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
      <ContextMenu.Item disabled={item.offline} onSelect={togglePin}
        ><Icon icon={pin.icon} size={14} /> {pin.label}</ContextMenu.Item
      >
      <ContextMenu.Item disabled={!can.canStop && !can.canFinish} onSelect={finish}
        ><Icon icon={action.icon} size={14} /> {action.label}</ContextMenu.Item
      >
    {/if}
    <ContextMenu.Separator />
    <ContextMenu.Item
      disabled={!can.canCopy}
      title={busy ? 'Stop the chat first' : undefined}
      onSelect={() => showCopyChatDialog(item, 'continue')}
    >
      <Icon icon={FolderOpenIcon} size={14} /> Continue in…
    </ContextMenu.Item>
    <ContextMenu.Item
      disabled={!can.canCopy}
      title={busy ? 'Stop the chat first' : undefined}
      onSelect={() => showCopyChatDialog(item, 'fork')}
    >
      <Icon icon={GitBranchIcon} size={14} /> Fork to…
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
