<!--
  @component
  Tooltip.Content -- styled tooltip content wrapper for Axome

  @param class - optional extra classes for the floating content
  @param sideOffset - gap between trigger and tooltip content
-->

<script lang="ts">
  import { Tooltip } from 'bits-ui'
  import { cn } from '$lib/utils/cn'
  import type { Snippet } from 'svelte'

  let {
    class: className,
    children,
    sideOffset = 8,
    side,
    align,
    customAnchor,
    allowTouch = false,
    ...rest
  }: {
    class?: string
    children?: Snippet
    sideOffset?: number
    side?: 'top' | 'right' | 'bottom' | 'left'
    align?: 'start' | 'center' | 'end'
    customAnchor?: string | HTMLElement | null
    allowTouch?: boolean
  } = $props()
</script>

<Tooltip.Portal>
  <Tooltip.Content
    {sideOffset}
    {side}
    {align}
    {customAnchor}
    class={cn(
      !allowTouch && 'touch:hidden',
      'z-50 max-w-80 rounded-lg border border-edge bg-raised px-3 py-2 text-sm leading-5 text-fg shadow-popover',
      className
    )}
    {...rest}
  >
    {#if children}{@render children()}{/if}
  </Tooltip.Content>
</Tooltip.Portal>
