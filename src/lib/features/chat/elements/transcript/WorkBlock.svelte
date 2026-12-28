<script lang="ts">
  import type { Snippet } from 'svelte'
  import {
    CancelCircleIcon,
    CircleCheckIcon,
    CircleIcon,
    CircleMinusIcon,
    PauseCircleIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { Spinner } from '$lib/components/ui/progress'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { formatCount, formatDuration } from '$lib/features/chat/format'
  import { chatShortcut } from '$lib/features/chat/keymap/bindings.svelte'
  import type { BlockView } from '$lib/features/chat/view'
  import { cn } from '$lib/utils/cn'
  import { disclose } from './disclose'
  import { countsLabel, workCounts, type TranscriptStep, type WorkSegment } from './groupSteps'

  let {
    segment,
    live,
    running = live,
    duration = null,
    bare = false,
    open,
    onView,
    render
  }: {
    segment: WorkSegment
    /** The active work phase of a running turn: drawn with a spinner. */
    live: boolean
    /** Whether the owning turn is still running (suppresses settled pause icons on split chunks). */
    running?: boolean
    /** Turn elapsed duration shown on the active live phase row so no redundant Working bar is needed. */
    duration?: number | null
    /** The turn's summary header is this step's toggle; render the body only. */
    bare?: boolean
    open: boolean
    onView: (id: string, view: BlockView) => void
    render: Snippet<[TranscriptStep]>
  } = $props()

  const counts = $derived(workCounts(segment.steps))
  const summary = $derived(countsLabel(counts))
  const heading = $derived(segment.title)
  const expandable = $derived(segment.steps.length > 0)
  const cycleKey = $derived(chatShortcut('cycleDetails'))
</script>

{#snippet statusIcon()}
  <span aria-hidden="true" class="flex h-5 w-3.5 shrink-0 items-center justify-center">
    {#if live && expandable}
      <Spinner size={12} class="text-accent" />
    {:else if segment.stepStatus === 'failed'}
      <Icon icon={CancelCircleIcon} size={12} class="text-danger" />
    {:else if segment.stepStatus === 'skipped'}
      <Icon icon={CircleMinusIcon} size={12} class="text-subtle" />
    {:else if segment.stepStatus === 'pending'}
      <Icon icon={CircleIcon} size={11} class="text-subtle opacity-55" />
    {:else if !running && segment.stepStatus === 'inProgress'}
      <Icon icon={PauseCircleIcon} size={12} class="text-warning" />
    {:else}
      <Icon icon={CircleCheckIcon} size={12} />
    {/if}
  </span>
{/snippet}

<div data-slot="work-block" data-view-id={bare ? undefined : segment.id} class="flex min-w-0 flex-col">
  {#if !bare && !expandable}
    <div class="flex min-h-7 w-full min-w-0 items-start gap-2 py-1 text-sm text-muted">
      {@render statusIcon()}
      <span
        class={cn(
          'min-w-0 flex-1 truncate leading-5',
          segment.stepStatus === 'skipped'
            ? 'text-subtle line-through'
            : segment.stepStatus === 'pending'
              ? 'text-subtle'
              : 'text-fg'
        )}>{heading ?? 'Step'}</span
      >
      {#if segment.stepStatus === 'skipped'}
        <span class="shrink-0 font-mono text-xs leading-5 text-subtle">skipped</span>
      {/if}
    </div>
  {:else if !bare}
    <button
      type="button"
      aria-expanded={open}
      title={cycleKey ? `Toggle step (${cycleKey} cycles all)` : 'Toggle step'}
      onclick={() => onView(segment.id, open ? 'collapsed' : 'preview')}
      class="flex min-h-7 w-full min-w-0 cursor-pointer items-start gap-2 rounded py-1 text-left text-sm text-muted transition-colors hover:text-fg focus-visible:shadow-focus-ring focus-visible:outline-none"
    >
      {@render statusIcon()}
      <span
        class={cn(
          'min-w-0 flex-1 leading-5',
          heading !== null
            ? segment.stepStatus === 'skipped'
              ? 'text-subtle line-through'
              : live
                ? 'text-bright'
                : 'text-fg'
            : 'tabular-nums',
          open ? 'wrap-anywhere' : 'truncate'
        )}>{heading ?? (summary || 'Work')}</span
      >
      {#if segment.parallel}
        <span class="shrink-0 rounded bg-surface px-1.5 py-0.5 font-mono text-2xs leading-4 text-accent">parallel</span>
      {/if}
      {#if live && duration !== null}
        <span class="shrink-0 font-mono text-xs leading-5 tabular-nums">{formatDuration(duration)}</span>
      {/if}
      {#if heading !== null && counts.calls}
        <span class="shrink-0 font-mono text-xs leading-5 tabular-nums">{formatCount(counts.calls, 'call')}</span>
      {/if}
      {#if counts.failed}
        <span class="shrink-0 font-mono text-xs leading-5 text-danger-bright">{counts.failed} failed</span>
      {/if}
      <span class="flex h-5 shrink-0 items-center"><DisclosureChevron {open} size={12} /></span>
    </button>
  {/if}
  {#if expandable && open}
    <div data-disclose transition:disclose={{ duration: 150 }} class={cn('min-w-0 pb-1.5', !bare && 'pt-0.5')}>
      <div class="relative flex min-w-0 flex-col gap-0.5">
        {#each segment.steps as step (step.id)}{@render render(step)}{/each}
      </div>
    </div>
  {/if}
</div>
