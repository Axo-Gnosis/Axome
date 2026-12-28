<!--
  @component
  ChatBackground — renders the active chat background (built-in Tidal Stipple,
  none, or a sandboxed custom HTML effect) with the user's configured opacity.
-->

<script module lang="ts">
  import type { StippleParams } from '$lib/components/ui/tidal-stipple'

  // Calmer field once a conversation has turns. Module-stable: TidalStipple transitions when this identity appears or goes.
  const ACTIVE_STIPPLE: Partial<StippleParams> = {
    intensity: 30,
    density: 42,
    tide: 4,
    topDensity: 5,
    dotBottom: 100,
    curveStart: 85,
    waveLength: 300,
    crest: 20
  }
</script>

<script lang="ts">
  import { TidalStipple } from '$lib/components/ui/tidal-stipple'
  import { cn } from '$lib/utils/cn'
  import HtmlBackground from './HtmlBackground.svelte'
  import {
    DEFAULT_BACKGROUND,
    EMPTY_BACKGROUND_LAYOUT_INPUT,
    NONE_BACKGROUND,
    type BackgroundLayoutInput,
    type BackgroundPhase
  } from './sandbox'
  import { getBackgroundOpacity } from './state.svelte'

  let {
    background,
    active = false,
    working = false,
    phase = 'empty',
    turnCount = 0,
    scrolled = false,
    mode = null,
    layout = EMPTY_BACKGROUND_LAYOUT_INPUT,
    pointerTarget = null,
    class: className
  }: {
    background: string
    active?: boolean
    working?: boolean
    phase?: BackgroundPhase
    turnCount?: number
    scrolled?: boolean
    mode?: string | null
    layout?: BackgroundLayoutInput
    pointerTarget?: HTMLElement | null
    class?: string
  } = $props()

  const opacity = $derived(getBackgroundOpacity())
</script>

{#if background !== NONE_BACKGROUND}
  <div
    data-slot="chat-background"
    class={cn('pointer-events-none absolute inset-0 -z-10 overflow-hidden', className)}
    style:opacity={opacity / 100}
    aria-hidden="true"
  >
    {#if background === DEFAULT_BACKGROUND}
      <TidalStipple params={active ? ACTIVE_STIPPLE : undefined} transitionMs={900} />
    {:else}
      <HtmlBackground
        id={background}
        {active}
        {working}
        {phase}
        {turnCount}
        {scrolled}
        {mode}
        {layout}
        {pointerTarget}
      />
    {/if}
  </div>
{/if}
