<!--
  @component
  UsageLimitRow — one usage limit as a full row: window and scope, meter with the warning
  mark, the value, and when it resets. Callers stack rows and own the dividers and padding.
-->

<script lang="ts">
  import type { AxoUsageLimit } from '$lib/types/backend'
  import { formatLimit, formatReset, formatWindowParts, limitTone } from './format'
  import UsageBar from './UsageBar.svelte'

  let {
    limit,
    warnAt,
    nowMs,
    trackClass
  }: {
    limit: AxoUsageLimit
    warnAt: number | null
    nowMs: number
    /** Bar track colour, to step off the row's surface. */
    trackClass?: string
  } = $props()

  const parts = $derived(formatWindowParts(limit))
  const tone = $derived(limitTone(limit, warnAt))
  const reset = $derived(formatReset(limit.resetsAt, nowMs))
  const { countOnly, value, detail } = $derived(formatLimit(limit))
  /** A percentage splits into a large number and a small sign. */
  const percent = $derived(/^(\d+)%$/.exec(value)?.[1] ?? null)
  const resets = $derived(reset && (reset.countdown ? `Resets ${reset.compact}` : 'Resets soon'))
  const valueTone = $derived(
    tone === 'danger' ? 'text-danger-bright' : tone === 'warning' ? 'text-warning-bright' : 'text-bright'
  )
</script>

<div class="grid grid-cols-[minmax(8rem,11rem)_minmax(0,1fr)_4.5rem_minmax(8rem,auto)] items-center gap-5">
  <div class="min-w-0">
    <div class="truncate text-md font-semibold text-bright">{parts.title}</div>
    {#if parts.scope}
      <div class="mt-0.5 truncate text-xs text-subtle">{parts.scope}</div>
    {/if}
  </div>
  {#if !countOnly}
    <UsageBar used={limit.used} {tone} thick markAt={limit.spend === null ? warnAt : null} class={trackClass} />
  {/if}
  <span
    class={['text-right font-mono font-bold', valueTone, countOnly ? 'col-span-2 truncate text-md' : 'text-3xl']}
    title={countOnly ? value : undefined}
  >
    {#if percent !== null}
      {percent}<span class="text-sm font-medium text-muted">%</span>
    {:else}
      {value}
    {/if}
  </span>
  <div class="min-w-0 text-right whitespace-nowrap">
    <div class="text-sm font-semibold text-fg">{detail ?? resets ?? ''}</div>
    {#if detail ? resets : reset?.countdown}
      <div class="mt-0.5 text-xs text-subtle">{detail ? resets : reset?.countdown}</div>
    {/if}
  </div>
</div>
