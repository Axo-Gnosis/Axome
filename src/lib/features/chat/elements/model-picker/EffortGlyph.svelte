<!--
  @component
  EffortGlyph — animated radial gauge for reasoning effort (`off` through `max`).

  `off` through `xhigh` smoothly sweep a radial arc from empty (`0`) through
  1/8 (`minimal`), 1/4 (`low`), 1/2 (`medium`), 3/4 (`high`) to a full ring
  (`xhigh`). `max` ignites the full ring with a warm core, a glowing halo and
  a gently rotating four-point star flare.

  When `backing` is true (used as the Rolling Eclipse Dial thumb), an opaque
  disc sits directly inside the `r=8` ring so the gauge rim itself is the thumb
  with zero double border, and `fraction` / `dragging` drive continuous charging.
-->

<script lang="ts" module>
  export const EFFORT_FRACTIONS: Readonly<Record<string, number>> = {
    '': 0,
    off: 0,
    minimal: 1 / 8,
    low: 1 / 4,
    medium: 2 / 4,
    high: 3 / 4,
    xhigh: 1,
    max: 1
  }
</script>

<script lang="ts">
  import { cn } from '$lib/utils/cn'

  const CIRCUMFERENCE = 2 * Math.PI * 8

  let {
    level = '',
    fraction: fractionOverride = null,
    maxActive,
    backing = false,
    dragging = false,
    size = 16,
    class: className
  }: {
    level?: string
    /** Continuous 0..1 fill while scrubbing the slider; null uses the discrete level. */
    fraction?: number | null
    /** Override max ignition state while scrubbing; defaults to `level === 'max'`. */
    maxActive?: boolean
    /** Render an opaque disc inside the r=8 ring so the glyph works as a borderless slider thumb. */
    backing?: boolean
    /** Disable arc/core transitions during active pointer dragging for 1:1 tracking. */
    dragging?: boolean
    size?: number
    class?: string
  } = $props()

  const fraction = $derived(
    fractionOverride !== null ? Math.max(0, Math.min(1, fractionOverride)) : (EFFORT_FRACTIONS[level] ?? 0)
  )
  const isMax = $derived(maxActive !== undefined ? maxActive : level === 'max')
  const isEmpty = $derived(fraction <= 0.02)
  const offset = $derived(CIRCUMFERENCE * (1 - fraction))
  const coreRadius = $derived(isMax ? 3.5 : isEmpty ? 0 : 1.2 + fraction * 1.1)
</script>

<svg
  xmlns="http://www.w3.org/2000/svg"
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  aria-hidden="true"
  data-slot="effort-glyph"
  data-level={level || 'default'}
  class={cn('shrink-0 overflow-visible', className)}
>
  <!-- Soft solar aura behind the ring on max -->
  <circle
    cx="12"
    cy="12"
    r={backing ? 9.5 : 8}
    class={cn(
      'origin-center fill-warning/25 transition-[opacity,transform] duration-med ease-out-quart',
      isMax ? 'scale-110 animate-pulse opacity-100 motion-reduce:animate-none' : 'scale-50 opacity-0'
    )}
  />

  <!-- Secondary diagonal solar rays (counter-rotating, rooted at the r=8 ring) -->
  <g
    class={cn(
      'origin-center transition-[opacity,transform] duration-slow ease-out-expo',
      isMax
        ? 'scale-100 opacity-100 *:origin-[12px_12px] *:animate-[spin_14s_linear_infinite_reverse] motion-reduce:*:animate-none'
        : 'scale-50 opacity-0'
    )}
  >
    <path
      d="M21 3 L18.9 7.5 L16.5 5.1 Z
         M21 21 L16.5 18.9 L18.9 16.5 Z
         M3 21 L5.1 16.5 L7.5 18.9 Z
         M3 3 L7.5 5.1 L5.1 7.5 Z"
      class="fill-warning"
    />
  </g>

  <!-- Primary cardinal nova spikes (rotating, rooted at the r=8 ring) -->
  <g
    class={cn(
      'origin-center transition-[opacity,transform] duration-slow ease-out-expo',
      isMax
        ? 'scale-100 opacity-100 *:origin-[12px_12px] *:animate-[spin_9s_linear_infinite] motion-reduce:*:animate-none'
        : 'scale-50 opacity-0'
    )}
  >
    <path
      d="M12 -2.6 L14.4 4.8 L9.6 4.8 Z
         M26.6 12 L19.2 14.4 L19.2 9.6 Z
         M12 26.6 L9.6 19.2 L14.4 19.2 Z
         M-2.6 12 L4.8 9.6 L4.8 14.4 Z"
      class="fill-warning-bright"
    />
  </g>

  {#if backing}
    <!-- Backing disc tucked directly inside the r=8 ring: zero double border -->
    <circle
      cx="12"
      cy="12"
      r="8"
      class={cn('transition-colors duration-fast ease-out-quart', isMax ? 'fill-ground' : 'fill-raised')}
    />
  {/if}

  <!-- Dim base track -->
  <circle
    cx="12"
    cy="12"
    r="8"
    stroke-width="2.25"
    class={cn(
      'transition-colors duration-fast ease-out-quart',
      level === '' && fractionOverride === null
        ? 'stroke-subtle/70 [stroke-dasharray:2_2.5]'
        : isMax
          ? 'stroke-warning/35'
          : 'stroke-fg/30'
    )}
  />

  <!-- Animated progress arc (starts at 12 o'clock; stays at r=8 and ignites on max) -->
  <circle
    cx="12"
    cy="12"
    r="8"
    stroke-width={isMax ? 2.5 : 2.25}
    stroke-linecap="round"
    stroke-dasharray={CIRCUMFERENCE}
    stroke-dashoffset={offset}
    class={cn(
      'origin-center -rotate-90',
      dragging
        ? 'transition-[stroke,stroke-width,opacity] duration-fast ease-out-quart'
        : 'transition-[stroke-dashoffset,stroke,stroke-width,opacity] duration-med ease-out-expo',
      isEmpty ? 'opacity-0' : 'opacity-100',
      isMax ? 'stroke-warning-bright' : 'stroke-accent'
    )}
  />

  <!-- Inner core pip that grows with effort and blazes white-hot inside the ring on max -->
  <circle
    cx="12"
    cy="12"
    r={coreRadius}
    class={cn(
      'origin-center',
      dragging ? 'transition-[fill,opacity] duration-fast ease-out-quart' : 'transition-all duration-med ease-out-expo',
      isEmpty ? 'scale-0 opacity-0' : 'scale-100 opacity-100',
      isMax ? 'fill-bright' : 'fill-accent'
    )}
  />
</svg>
