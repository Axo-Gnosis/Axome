<!--
  @component
  RailButton — an icon on the sidebar rail: right-side tooltip carrying the
  label and the item's current state, a bottom-right status dot (none when
  idle), `active` pins the hover look. Bits triggers wrap it through their
  `child` snippet.
-->

<script lang="ts">
  import { IconButton } from '$lib/components/ui/button'
  import { StatusDot, type StatusTone, type ToneStatus } from '$lib/components/ui/status-dot'
  import type { Snippet } from 'svelte'

  let {
    label,
    status = null,
    showStatusDot = true,
    dotTone = null,
    active = false,
    tooltipSide = 'right',
    suppressTooltip = false,
    children,
    ...rest
  }: {
    label: string
    status?: ToneStatus | null
    showStatusDot?: boolean
    /** Optional explicit corner-dot tone, independent of `status.tone` (e.g. alert dot on a healthy pinned gauge). */
    dotTone?: StatusTone | null
    active?: boolean
    tooltipSide?: 'top' | 'bottom' | 'left' | 'right'
    suppressTooltip?: boolean
    children: Snippet
    [key: string]: unknown
  } = $props()

  const accessibleLabel = $derived(status ? `${label} · ${status.text}` : label)
  const resolvedDotTone = $derived(dotTone ?? (showStatusDot && status && status.tone !== 'idle' ? status.tone : null))
</script>

<IconButton
  size="md"
  tooltip={suppressTooltip ? undefined : accessibleLabel}
  ariaLabel={accessibleLabel}
  {tooltipSide}
  {active}
  class="relative"
  {...rest}
>
  {#if resolvedDotTone}
    <!-- Surface-agnostic cutout: dot (size-1.5 = 6px) at right-1/bottom-1 (4px) centers at 7px from corner; 5px radius leaves a 2px gap matching border-2. -->
    <span
      class="inline-flex size-full items-center justify-center [mask-image:radial-gradient(circle_at_calc(100%_-_7px)_calc(100%_-_7px),transparent_5px,black_5.5px)]"
    >
      {@render children()}
    </span>
    <StatusDot tone={resolvedDotTone} size="sm" class="pointer-events-none absolute right-1 bottom-1" />
  {:else}
    {@render children()}
  {/if}
</IconButton>
