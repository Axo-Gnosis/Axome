<script lang="ts" module>
  import {
    FileCheckIcon,
    HelpCircleIcon,
    MessageSquareIcon,
    MessagesSquareIcon,
    PauseCircleIcon,
    PinIcon,
    TerminalIcon,
    TriangleAlertIcon,
    WifiOffIcon
  } from '@hugeicons/core-free-icons'
  import { statusToneText } from '$lib/components/ui/status-dot'

  const glyphs = {
    question: [HelpCircleIcon, statusToneText.waiting],
    review: [FileCheckIcon, statusToneText.waiting],
    failed: [TriangleAlertIcon, statusToneText.danger],
    interrupted: [PauseCircleIcon, statusToneText.waiting],
    reply: [MessageSquareIcon, 'text-bright'],
    updated: [MessageSquareIcon, 'text-bright'],
    offline: [WifiOffIcon, statusToneText.idle],
    command: [TerminalIcon, statusToneText.working],
    agents: [null, statusToneText.working],
    working: [null, statusToneText.working],
    done: [null, statusToneText.idle]
  } as const

  const STATUS_GLYPH = 'me-1 inline-block align-[-0.125em]'
</script>

<script lang="ts">
  import { Spinner } from '$lib/components/ui/progress'
  import Icon from '$lib/icons/Icon.svelte'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import { cn } from '$lib/utils/cn'
  import { formatRowTime, isUnread, type InboxItem } from './items'
  import type { RowDescription, RowVariant } from './presentation'
  import { highlightSegments } from './query'

  let {
    item,
    variant,
    reason,
    needles,
    nowMs
  }: {
    item: InboxItem
    variant: RowVariant
    reason: RowDescription
    needles: readonly string[]
    nowMs: number
  } = $props()

  const compact = $derived(variant === 'compact')
  const searching = $derived(variant === 'search')
  const unread = $derived(isUnread(item))
  const bright = $derived(item.selected || unread)
  const time = $derived(formatRowTime(item.updatedAt, nowMs, searching ? 'result' : compact ? 'clock' : 'age'))
  const message = $derived(item.offline ? null : item.lastMessage)
  const idlePreview = $derived(!searching && reason.kind === 'idle' && message)
</script>

{#snippet highlighted(text: string)}
  {#each highlightSegments(text, needles) as seg, i (i)}
    {#if seg.match}<mark class="bg-accent/25 text-bright">{seg.text}</mark>{:else}{seg.text}{/if}
  {/each}
{/snippet}

{#snippet location()}
  <span class={cn('flex min-w-0 font-mono text-xs text-muted', compact ? 'max-w-[38%]' : 'max-w-[55%]')}>
    {#if item.remote}<span class="max-w-[45%] truncate">{@render highlighted(item.machine)}</span>:{/if}
    <span class="truncate text-(color:--path-color)">{@render highlighted(item.folder)}</span>
  </span>
{/snippet}

{#snippet status()}
  {#if reason.kind !== 'idle'}
    {@const [icon, color] = glyphs[reason.kind]}
    <!-- Inline, not flex: flex centers the glyph on the line box (descender room included), so it sits below the capitals.
         Sitting it 0.125em under the baseline centers it on the cap height for any interface font. -->
    <span class={cn('shrink-0 font-mono text-xs whitespace-nowrap', color)}
      >{#if icon}<Icon {icon} size={11} class={STATUS_GLYPH} />{:else if reason.kind !== 'done'}<Spinner
          size={11}
          class={cn(STATUS_GLYPH, 'motion-reduce:*:animate-none')}
        />{/if}{#if reason.kind === 'agents'}
        <span class="@max-[240px]:hidden">{reason.label}</span>
        <span class="@[240px]:hidden">{reason.label.replace('subagent', 'agent')}</span>
      {:else}
        {reason.label}
      {/if}
    </span>
  {/if}
{/snippet}

{#snippet timestamp()}
  {#if time}
    <span
      class={cn(
        'ms-auto shrink-0 font-mono text-xs tabular-nums group-hover/inbox:text-muted',
        item.selected ? 'text-muted' : 'text-subtle',
        (searching || (!compact && reason.kind !== 'idle')) && '@max-[240px]:hidden'
      )}>{time}</span
    >
  {/if}
{/snippet}

<span class={cn('flex min-w-0 flex-1 gap-1.5', compact ? 'items-center' : 'items-start')}>
  <NamedIcon
    name={item.icon}
    fallback={MessagesSquareIcon}
    size={13}
    class={cn('shrink-0', !compact && 'mt-px', bright ? 'text-bright' : 'text-muted', item.offline && 'opacity-50')}
  />
  <span class="flex min-w-0 flex-1 flex-col gap-0.5">
    <span
      class="flex min-w-0 items-center gap-1.5 group-hover/sidebar-row:pe-12 group-has-[:focus-visible]/sidebar-row:pe-12"
    >
      <span
        class={cn(
          'min-w-0 truncate text-sm',
          compact ? 'text-muted' : 'text-fg',
          bright && 'text-bright',
          unread && 'font-semibold',
          item.offline && 'opacity-50'
        )}>{@render highlighted(item.title)}</span
      >
      {#if searching && item.pinned}<Icon icon={PinIcon} size={11} class="shrink-0 text-muted" />{/if}
    </span>
    {#if !compact}
      <span class="flex min-w-0 items-center gap-1.5 font-mono text-xs text-muted">
        {@render location()}
        {#if idlePreview}
          <span class="text-subtle">·</span>
          <span class="min-w-0 flex-1 truncate">{idlePreview.role === 'user' ? 'You: ' : ''}{idlePreview.text}</span>
        {:else}
          {@render status()}
        {/if}
        {@render timestamp()}
      </span>
      {#if searching && message}
        <span class="truncate text-xs text-fg"
          ><span class="text-subtle">{message.role === 'user' ? 'You' : 'Agent'}:</span>
          {@render highlighted(message.text)}</span
        >
      {:else if variant === 'attention' && reason.detail}
        <span class="line-clamp-2 text-xs wrap-anywhere text-fg"
          >{#if reason.kind === 'reply'}<span class="text-subtle">Agent:</span>{' '}{/if}{reason.detail}</span
        >
      {/if}
    {/if}
  </span>
  {#if compact}
    {@render location()}
    {#if item.offline}{@render status()}{:else}{@render timestamp()}{/if}
  {/if}
</span>
