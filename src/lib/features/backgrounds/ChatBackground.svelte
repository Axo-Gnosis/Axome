<!--
  @component
  ChatBackground — renders the active chat background (bundled or custom sandboxed HTML effect)
  with the user's configured opacity.
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import HtmlBackground from './HtmlBackground.svelte'
  import {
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
    <HtmlBackground id={background} {active} {working} {phase} {turnCount} {scrolled} {mode} {layout} {pointerTarget} />
  </div>
{/if}
