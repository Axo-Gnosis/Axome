<!--
  @component
  TurnRail — the chat's turns as a column of marks: a dot jumps to its turn, a pill to the start of
  the ten turns folded into it (see `railStops`).
-->

<script lang="ts">
  import type { Turn } from '$lib/features/chat/turns'
  import { cn } from '$lib/utils/cn'
  import { railStops, turnPreview, userLabel, type RailStop } from './turnRail'

  let {
    turns,
    activeTurnId,
    onJump
  }: {
    turns: Turn[]
    activeTurnId: string | null
    onJump: (turnId: string) => void
  } = $props()

  let navEl = $state<HTMLElement>()
  let listEl = $state<HTMLElement>()
  let tooltipHeight = $state(0)

  const activeIndex = $derived.by(() => {
    const index = turns.findIndex(({ id }) => id === activeTurnId)
    return index < 0 ? turns.length - 1 : index
  })
  const stops = $derived(railStops(turns.length, activeIndex))
  const layout = $derived(stops.map(({ from }) => from).join())
  // Folding moves every mark, so a preview measured before it would point at the wrong one.
  let hovered = $derived.by<{ from: number; centerY: number; navHeight: number } | null>(() => {
    layout
    return null
  })

  const hoveredStop = $derived(hovered && stops.find(({ from }) => from === hovered?.from))
  const preview = $derived(
    hoveredStop && hoveredStop.from === hoveredStop.to ? turnPreview(turns[hoveredStop.from]) : null
  )
  // Keep the popover aligned with the hovered mark without clipping near the top/bottom edges.
  const clampedTop = $derived.by(() => {
    if (!hovered) return 0
    const half = tooltipHeight / 2
    return Math.max(half, Math.min(hovered.navHeight - half, hovered.centerY))
  })

  function show({ from }: RailStop, button: HTMLElement) {
    if (!navEl) return
    const navRect = navEl.getBoundingClientRect()
    const btnRect = button.getBoundingClientRect()
    hovered = { from, centerY: btnRect.top - navRect.top + btnRect.height / 2, navHeight: navRect.height }
  }

  function hide({ from }: RailStop) {
    if (hovered?.from === from) hovered = null
  }

  function label({ from, to }: RailStop) {
    return from === to
      ? `Jump to turn ${from + 1} of ${turns.length}`
      : `Jump to turns ${from + 1}–${to + 1} of ${turns.length}`
  }

  // A rail taller than the pane scrolls: keep the current dot in it, with a few marks either side.
  $effect(() => {
    layout
    const dot = listEl?.children[stops.findIndex(({ from }) => from === activeIndex)]
    if (!listEl || !(dot instanceof HTMLElement)) return
    const margin = 42
    const lowest = dot.offsetTop + dot.offsetHeight + margin - listEl.clientHeight
    listEl.scrollTop = Math.min(Math.max(listEl.scrollTop, lowest), dot.offsetTop - margin)
  })
</script>

<nav
  bind:this={navEl}
  aria-label="Turn navigation"
  class="pointer-events-none absolute inset-y-3 right-1.5 z-20 flex items-center"
>
  <div
    bind:this={listEl}
    class="pointer-events-auto relative flex max-h-full scrollbar-none flex-col items-center overflow-y-auto py-1"
  >
    <!-- Keyed by first turn: a clicked pill becomes that turn's dot and keeps keyboard focus. -->
    {#each stops as stop (turns[stop.from].id)}
      {@const folded = stop.from !== stop.to}
      {@const active = stop.from === activeIndex}
      {@const isHovered = hovered?.from === stop.from}
      <button
        type="button"
        aria-label={label(stop)}
        aria-current={active ? 'location' : undefined}
        class={cn(
          'group flex w-4 shrink-0 cursor-pointer items-center justify-center rounded-full focus-visible:shadow-focus-ring focus-visible:outline-none',
          folded ? 'h-5' : 'h-3.5'
        )}
        onmouseenter={(event) => show(stop, event.currentTarget)}
        onmouseleave={() => hide(stop)}
        onfocus={(event) => show(stop, event.currentTarget)}
        onblur={() => hide(stop)}
        onclick={() => onJump(turns[stop.from].id)}
      >
        <span
          class={cn(
            'block rounded-full',
            folded
              ? ['h-3.5 w-1.5', isHovered ? 'bg-muted' : 'bg-subtle/80 group-hover:bg-muted']
              : active
                ? 'size-2 bg-bright'
                : isHovered
                  ? 'size-2 bg-muted'
                  : 'size-1.5 bg-subtle/80 group-hover:size-2 group-hover:bg-muted'
          )}
        ></span>
      </button>
    {/each}
  </div>

  {#if hovered && hoveredStop}
    <div
      role="tooltip"
      bind:offsetHeight={tooltipHeight}
      style:top={`${clampedTop}px`}
      class="pointer-events-none absolute right-6 w-72 max-w-[min(18rem,calc(100vw-6rem))] -translate-y-1/2 rounded-xl border border-edge-strong bg-surface/95 px-3.5 py-2.5 shadow-popover backdrop-blur-sm"
    >
      {#if preview}
        <p class="line-clamp-2 text-sm leading-snug font-semibold text-bright">{preview.user}</p>
        {#if preview.agent}
          <p class="mt-1 line-clamp-3 text-sm leading-snug text-fg/90">{preview.agent}</p>
        {/if}
        <div class="mt-2 flex items-center justify-between gap-3 text-xs text-muted tabular-nums">
          <span>{hoveredStop.from + 1} of {turns.length}</span>
          {#if preview.time}
            <span>{preview.time}</span>
          {/if}
        </div>
      {:else}
        {#each turns.slice(hoveredStop.from, hoveredStop.to + 1) as turn, index (turn.id)}
          <p class="flex gap-2 text-sm leading-snug text-fg">
            <span class="w-6 shrink-0 text-right text-subtle tabular-nums">{hoveredStop.from + index + 1}</span>
            <span class="truncate">{userLabel(turn)}</span>
          </p>
        {/each}
        <p class="mt-2 text-xs text-muted tabular-nums">
          {hoveredStop.from + 1}–{hoveredStop.to + 1} of {turns.length}
        </p>
      {/if}
    </div>
  {/if}
</nav>
