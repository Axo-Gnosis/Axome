<script lang="ts" module>
  import {
    Alert02Icon,
    BotIcon,
    CheckmarkCircle02Icon,
    FileValidationIcon,
    HelpCircleIcon,
    Layers01Icon,
    Message01Icon,
    PauseCircleIcon,
    TerminalIcon,
    WifiDisconnected01Icon
  } from '@hugeicons/core-free-icons'
  import type { IconData } from '$lib/icons/Icon.svelte'
  import type { RowDescription } from './presentation'

  type ReasonGlyph = { icon: IconData; tone: string } | { spinner: true; tone: string }

  const REASON_GLYPHS: Record<Exclude<RowDescription['kind'], 'idle'>, ReasonGlyph> = {
    question: { icon: HelpCircleIcon, tone: 'text-warning' },
    review: { icon: FileValidationIcon, tone: 'text-warning' },
    artifact: { icon: Layers01Icon, tone: 'text-warning' },
    failed: { icon: Alert02Icon, tone: 'text-danger' },
    interrupted: { icon: PauseCircleIcon, tone: 'text-warning' },
    reply: { icon: Message01Icon, tone: 'text-bright' },
    updated: { icon: Message01Icon, tone: 'text-bright' },
    agents: { icon: BotIcon, tone: 'text-accent' },
    command: { icon: TerminalIcon, tone: 'text-accent' },
    working: { spinner: true, tone: 'text-accent' },
    offline: { icon: WifiDisconnected01Icon, tone: 'text-muted' },
    done: { icon: CheckmarkCircle02Icon, tone: 'text-subtle' }
  }
</script>

<script lang="ts">
  import { Spinner } from '$lib/components/ui/progress'
  import { GitBranchIcon, MessagesSquareIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import { cn } from '$lib/utils/cn'
  import { formatRowTime, isUnread, type InboxItem } from './items'
  import { isDefaultBranch, isWaitingRow } from './presentation'
  import { highlightSegments } from './query'

  let {
    item,
    searching,
    branch,
    reason,
    needles,
    nowMs,
    singleLine = false,
    hasAction = false
  }: {
    item: InboxItem
    searching: boolean
    branch: string | null
    reason: RowDescription
    needles: readonly string[]
    nowMs: number
    singleLine?: boolean
    hasAction?: boolean
  } = $props()

  const unread = $derived(isUnread(item))
  const showBranch = $derived(!isDefaultBranch(branch))
  const time = $derived(
    reason.kind === 'offline' && !searching ? null : formatRowTime(item.updatedAt, nowMs, searching ? 'result' : 'age')
  )
  const titleHighlighted = $derived(searching ? highlightSegments(item.title, needles) : null)
  const preview = $derived(item.lastMessage)
  const previewHighlighted = $derived(searching && preview ? highlightSegments(preview.text, needles) : null)
  const glyph = $derived(reason.kind === 'idle' ? null : REASON_GLYPHS[reason.kind])

  const activeTitle = $derived(unread || isWaitingRow(reason.kind))
  const titleClass = $derived(
    cn(
      'min-w-0 flex-1 truncate text-sm',
      item.done
        ? 'text-muted'
        : activeTitle
          ? 'font-semibold text-bright'
          : item.selected
            ? 'font-medium text-bright'
            : 'text-fg'
    )
  )
</script>

{#snippet highlighted(segments: ReturnType<typeof highlightSegments>)}
  {#each segments as segment, index (index)}
    {#if segment.match}
      <mark class="rounded-sm bg-accent-bg px-0.5 text-accent">{segment.text}</mark>
    {:else}{segment.text}{/if}
  {/each}
{/snippet}

{#snippet stateIndicator()}
  {#if glyph}
    <span class={cn('inline-flex shrink-0 items-center gap-1', glyph.tone)}>
      {#if 'spinner' in glyph}
        <Spinner size={11} />
      {:else}
        <Icon icon={glyph.icon} size={11} class="shrink-0" />
      {/if}
      <span>{reason.label}</span>
    </span>
  {/if}
{/snippet}

<div class="flex min-w-0 flex-1 flex-col gap-0.5">
  <!-- Row 1: chat icon + title + time -->
  <div
    class={cn(
      'flex min-w-0 items-center gap-1.5',
      hasAction && !singleLine && 'group-hover/sidebar-row:pe-7 group-has-[:focus-visible]/sidebar-row:pe-7'
    )}
  >
    <NamedIcon
      name={item.icon}
      fallback={MessagesSquareIcon}
      size={13}
      class={cn('shrink-0', item.selected ? 'text-bright' : 'text-muted')}
    />
    <span class={titleClass}>
      {#if titleHighlighted}{@render highlighted(titleHighlighted)}{:else}{item.title}{/if}
    </span>
    {#if time}
      <span
        class={cn(
          'shrink-0 font-mono text-2xs text-subtle tabular-nums',
          hasAction && 'group-hover/sidebar-row:hidden group-has-[:focus-visible]/sidebar-row:hidden'
        )}>{time}</span
      >
    {/if}
  </div>

  <!-- Row 2: metadata (omitted for idle local chats on default branch) -->
  {#if !singleLine}
    <div class="flex min-w-0 items-center gap-1.5 ps-[19px] text-xs">
      {#if searching}
        <span class="min-w-0 truncate font-mono">
          {#if item.remote}<span class="text-muted">{item.machine}:</span>{/if}<span class="text-(color:--path-color)"
            >{item.folder}</span
          >
        </span>
      {:else if item.remote}
        <span class="shrink-0 font-mono text-muted">{item.machine}</span>
      {/if}
      {#if showBranch}
        <span class="inline-flex min-w-0 shrink items-center gap-0.5 font-mono text-muted">
          <Icon icon={GitBranchIcon} size={10} class="shrink-0 text-subtle" />
          <span class="truncate">{branch}</span>
        </span>
      {/if}
      {#if reason.kind !== 'idle'}
        {@render stateIndicator()}
      {/if}
    </div>
  {/if}

  <!-- Row 3: attention detail (2 lines) or search snippet (1 line) -->
  {#if !searching && reason.detail}
    <p class="line-clamp-2 ps-[19px] text-xs leading-snug wrap-anywhere text-fg/85">
      {#if reason.kind === 'reply'}<span class="text-muted">Agent: </span>{/if}{reason.detail}
    </p>
  {:else if searching && preview && previewHighlighted}
    <p class="truncate ps-[19px] text-xs text-muted">
      <span class="text-subtle">{preview.role === 'user' ? 'You' : 'Agent'}: </span>{@render highlighted(
        previewHighlighted
      )}
    </p>
  {/if}
</div>
