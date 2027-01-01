<!--
  @component
  EffortSlider — Rolling Eclipse Dial inside a pill trough for choosing reasoning effort.

  The borderless `EffortGlyph` rolls inside a recessed 32px pill trough with a soft
  directional accent wash (warming to amber on `max`) and subtle detent dots along the
  channel. Dragging continuously charges the radial arc and core pip in real time before
  snapping cleanly to the nearest stop on release.
-->
<script lang="ts" module>
  import type { ChatThinking } from '$lib/types/backend'

  export interface EffortPreview {
    level: ChatThinking | null
    isMax: boolean
  }
</script>

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import EffortGlyph, { EFFORT_FRACTIONS } from './EffortGlyph.svelte'
  import { EFFORT_SHORT_LABELS, nearestStopIndex } from './selector'

  let {
    stops,
    value,
    defaultLabel = 'Default',
    disabled = false,
    onChange,
    onPreview
  }: {
    stops: readonly (ChatThinking | null)[]
    value: ChatThinking | null
    defaultLabel?: string
    disabled?: boolean
    onChange: (next: ChatThinking | null) => void
    /** Fired while dragging so the dock header description updates live; null when settled. */
    onPreview?: (preview: EffortPreview | null) => void
  } = $props()

  let troughEl: HTMLDivElement | undefined = $state()
  let dragRatio = $state<number | null>(null)
  let activePointerId: number | null = null

  const settledIndex = $derived(nearestStopIndex(stops, value))

  const maxIdx = $derived(Math.max(0, stops.length - 1))
  const settledRatio = $derived(maxIdx > 0 ? settledIndex / maxIdx : 0.5)
  const dragging = $derived(dragRatio !== null)
  const ratio = $derived(dragRatio ?? settledRatio)

  function previewFor(nextRatio: number): EffortPreview {
    const idx = maxIdx > 0 ? Math.round(nextRatio * maxIdx) : 0
    const level = stops[idx] ?? null
    return { level, isMax: level === 'max' && nextRatio >= 0.92 }
  }

  const liveIndex = $derived(maxIdx > 0 ? Math.round(ratio * maxIdx) : 0)
  const live = $derived<EffortPreview>(
    dragRatio !== null ? previewFor(dragRatio) : { level: value, isMax: value === 'max' }
  )
  const liveStop = $derived(live.level)
  const isMax = $derived(live.isMax)

  const liveFraction = $derived.by(() => {
    if (dragRatio === null || maxIdx === 0) return null
    const pos = dragRatio * maxIdx
    const lo = Math.floor(pos)
    const hi = Math.min(maxIdx, Math.ceil(pos))
    const t = pos - lo
    const fLo = EFFORT_FRACTIONS[stops[lo] ?? ''] ?? 0
    const fHi = EFFORT_FRACTIONS[stops[hi] ?? ''] ?? 1
    return fLo + (fHi - fLo) * t
  })

  const thumbLeft = $derived(`calc(16px + ${ratio} * (100% - 32px))`)
  const washWidth = $derived(`calc(28px + ${ratio} * (100% - 28px))`)

  function ratioFromClientX(clientX: number): number {
    if (!troughEl) return settledRatio
    const rect = troughEl.getBoundingClientRect()
    const pad = 16
    const usable = Math.max(1, rect.width - pad * 2)
    return Math.max(0, Math.min(1, (clientX - rect.left - pad) / usable))
  }

  function onPointerDown(event: PointerEvent & { currentTarget: HTMLDivElement }) {
    if (disabled || !stops.length || (event.pointerType === 'mouse' && event.button !== 0)) return
    event.preventDefault()
    activePointerId = event.pointerId
    try {
      event.currentTarget.setPointerCapture(event.pointerId)
    } catch {
      // Synthetic or already-ended pointers cannot be captured; fall back cleanly.
    }
    const nextRatio = ratioFromClientX(event.clientX)
    dragRatio = nextRatio
    onPreview?.(previewFor(nextRatio))
  }

  function onPointerMove(event: PointerEvent & { currentTarget: HTMLDivElement }) {
    if (dragRatio === null || event.pointerId !== activePointerId) return
    const nextRatio = ratioFromClientX(event.clientX)
    dragRatio = nextRatio
    onPreview?.(previewFor(nextRatio))
  }

  function finishDrag(event: PointerEvent & { currentTarget: HTMLDivElement }) {
    if (dragRatio === null || event.pointerId !== activePointerId) return
    const idx = maxIdx > 0 ? Math.round(dragRatio * maxIdx) : 0
    activePointerId = null
    dragRatio = null
    onPreview?.(null)
    onChange(stops[idx] ?? null)
  }

  function onSliderKeyDown(event: KeyboardEvent) {
    if (disabled || !stops.length) return
    let nextIdx: number | null = null
    if (event.key === 'ArrowRight' || event.key === 'ArrowUp') {
      nextIdx = Math.min(maxIdx, settledIndex + 1)
    } else if (event.key === 'ArrowLeft' || event.key === 'ArrowDown') {
      nextIdx = Math.max(0, settledIndex - 1)
    } else if (event.key === 'Home') {
      nextIdx = 0
    } else if (event.key === 'End') {
      nextIdx = maxIdx
    }
    if (nextIdx === null) return
    event.preventDefault()
    onChange(stops[nextIdx] ?? null)
  }
</script>

<div data-slot="effort-slider" class="flex flex-col gap-1.5">
  <div class="relative h-5 w-full select-none">
    {#each stops as stop, index (stop ?? '')}
      {@const active = dragging ? index === liveIndex : stop === value}
      {@const stopRatio = maxIdx > 0 ? index / maxIdx : 0.5}
      {@const isFirst = index === 0 && maxIdx > 0}
      {@const isLast = index === maxIdx && maxIdx > 0}
      <button
        type="button"
        tabindex={-1}
        aria-hidden="true"
        data-selected={active ? '' : undefined}
        {disabled}
        style:left={isFirst ? '0px' : isLast ? undefined : `calc(16px + ${stopRatio} * (100% - 32px))`}
        style:right={isLast ? '0px' : undefined}
        class={cn(
          'absolute top-1/2 -translate-y-1/2 cursor-pointer rounded py-0.5 font-medium whitespace-nowrap transition-colors duration-fast focus-visible:shadow-focus-ring focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50',
          stops.length >= 7 ? 'px-0.5 text-2xs' : 'px-1 text-xs',
          !isFirst && !isLast && '-translate-x-1/2',
          stop === null && 'italic',
          active
            ? stop === 'max'
              ? 'font-semibold text-warning-bright'
              : 'font-semibold text-bright'
            : 'text-subtle hover:text-fg'
        )}
        onmousedown={(event) => event.preventDefault()}
        onclick={() => {
          activePointerId = null
          dragRatio = null
          onPreview?.(null)
          onChange(stop)
        }}
      >
        {stop ? EFFORT_SHORT_LABELS[stop] : defaultLabel}
      </button>
    {/each}
  </div>

  <div
    bind:this={troughEl}
    role="slider"
    tabindex={disabled ? -1 : 0}
    aria-label="Reasoning effort"
    aria-valuemin={0}
    aria-valuemax={maxIdx}
    aria-valuenow={settledIndex}
    aria-valuetext={liveStop ? EFFORT_SHORT_LABELS[liveStop] : defaultLabel}
    aria-disabled={disabled || undefined}
    class={cn(
      'relative h-8 w-full touch-none rounded-full border bg-ground transition-colors duration-fast select-none focus-visible:border-accent focus-visible:shadow-focus-ring focus-visible:outline-none',
      disabled ? 'cursor-not-allowed opacity-50' : 'cursor-pointer',
      isMax ? 'border-warning/45' : 'border-edge'
    )}
    onpointerdown={onPointerDown}
    onpointermove={onPointerMove}
    onpointerup={finishDrag}
    onpointercancel={finishDrag}
    onlostpointercapture={finishDrag}
    onkeydown={onSliderKeyDown}
  >
    <!-- Clipped inner layer for the directional wash and detent dots -->
    <div class="pointer-events-none absolute inset-0 overflow-hidden rounded-full">
      <div
        style:width={washWidth}
        class={cn(
          'absolute inset-y-0 left-0 rounded-full bg-linear-to-r',
          dragging ? 'transition-none' : 'transition-[width] duration-fast ease-drawer',
          isMax ? 'from-accent/10 to-warning/30' : 'from-accent/8 to-accent/26'
        )}
      ></div>
      {#if stops.length > 1}
        <div class="absolute inset-x-4 inset-y-0 flex items-center justify-between">
          {#each stops as stop, index (stop ?? '')}
            {@const passed = index / maxIdx <= ratio + 0.01}
            <span
              class={cn(
                'size-1 rounded-full transition-colors duration-fast',
                passed ? (isMax ? 'bg-warning/65' : 'bg-accent/60') : 'bg-fg/20'
              )}
            ></span>
          {/each}
        </div>
      {/if}
    </div>

    <!-- Borderless EffortGlyph thumb — overflow-visible lets max solar rays shine past the pill -->
    <div
      style:left={thumbLeft}
      class={cn(
        'pointer-events-none absolute top-1/2 z-10 flex size-6.5 -translate-x-1/2 -translate-y-1/2 items-center justify-center',
        dragging ? 'transition-none' : 'transition-[left] duration-fast ease-drawer'
      )}
    >
      <EffortGlyph level={liveStop ?? ''} fraction={liveFraction} maxActive={isMax} backing {dragging} size={26} />
    </div>
  </div>
</div>
