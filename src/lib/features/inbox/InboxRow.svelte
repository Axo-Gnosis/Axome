<script lang="ts">
  import { onDestroy } from 'svelte'
  import { IconButton } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import {
    CheckIcon,
    CopyIcon,
    PinIcon,
    PinOffIcon,
    StopIcon,
    UndoIcon,
    FolderOpenIcon,
    GitBranchIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { modelName } from '$lib/features/chat/format'
  import { displayLocation } from '$lib/features/machines/state.svelte'
  import { markChatDone, pinChat, reopenChat, stopChat } from '$lib/features/workbench/actions.svelte'
  import { openChat } from '$lib/features/workbench/state.svelte'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { getPathColor } from '$lib/utils/pathColor'
  import { showCopyChatDialog } from './copy.svelte'
  import InboxRowContent from './InboxRowContent.svelte'
  import { chatActions, formatRowTime, type InboxItem } from './items'
  import { describeRow, rowHeight, statusText, type RowVariant } from './presentation'

  let {
    item,
    nowMs,
    variant,
    needles = [],
    kbdFocused = false,
    onRemove,
    onContextMenuOpenChange
  }: {
    item: InboxItem
    variant: RowVariant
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
  const pathColor = $derived(getPathColor(item.folderPath))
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

{#snippet actions()}
  <IconButton class="hover:bg-overlay" tooltip={action.label} onclick={finish}
    ><Icon icon={action.icon} size={12} /></IconButton
  >
  <IconButton class="hover:bg-overlay" tooltip={pin.label} onclick={togglePin}
    ><Icon icon={pin.icon} size={12} /></IconButton
  >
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
            actionPlacement="top-end"
            class={cn(
              'group/inbox',
              item.selected && 'inbox-current hover:bg-transparent',
              variant === 'attention' && 'h-auto py-2',
              kbdFocused && 'shadow-focus-ring'
            )}
            style={`${variant === 'attention' ? '' : `height: ${rowHeight[variant]}px; `}--path-color: ${pathColor}`}
            aria-label={`${item.title} · ${location} · ${status}`}
            data-inbox-key={item.key}
            disabled={item.offline}
            aria-current={item.selected}
            actions={can.canStop || can.canFinish ? actions : undefined}
          >
            <InboxRowContent {item} {variant} {reason} {needles} {nowMs} />
          </SidebarRow>
        {/snippet}
      </Tooltip.Trigger>
      <Tooltip.Content side="right" sideOffset={6} class="flex w-72 flex-col gap-1.5 px-3 py-2.5">
        <p class="font-semibold text-bright">{item.title}</p>
        <p class="font-mono text-xs break-all text-muted">{location}</p>
        <p class="text-xs text-muted">
          {status}{#if item.model}
            · {modelName(item.model)}{/if}
          {#if item.messageCount !== null}
            · {item.messageCount} {item.messageCount === 1 ? 'message' : 'messages'}{/if}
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

<style>
  :global(.inbox-current) {
    position: relative;
    background-image: linear-gradient(
      270deg,
      color-mix(in srgb, var(--path-color) var(--far, 18%), transparent) 0%,
      color-mix(in srgb, var(--path-color) var(--middle, 8%), transparent) 46%,
      color-mix(in srgb, var(--path-color) var(--near, 1.5%), transparent) 100%
    );
  }

  :global(.inbox-current:hover) {
    --far: 22%;
    --middle: 10%;
    --near: 3%;
  }

  :global(.inbox-current::before) {
    content: '';
    pointer-events: none;
    position: absolute;
    inset: 0 auto 0 0;
    width: 3px;
    background: var(--path-color);
    box-shadow: 0 0 10px var(--path-color);
  }
</style>
