<script lang="ts">
  import { Popover } from 'bits-ui'
  import { cn } from '$lib/utils/cn'
  import type { Snippet } from 'svelte'

  let {
    class: className,
    style,
    children,
    sideOffset = 8,
    align,
    side,
    customAnchor,
    ...rest
  }: {
    class?: string
    style?: string
    children?: Snippet
    sideOffset?: number
    align?: 'start' | 'center' | 'end'
    side?: 'top' | 'right' | 'bottom' | 'left'
    customAnchor?: HTMLElement | string | null
    /** Called when the popover would focus its first focusable child; prevent it to focus something else. */
    onOpenAutoFocus?: (event: Event) => void
    /** Called when the popover closes and would restore focus to its trigger. */
    onCloseAutoFocus?: (event: Event) => void
    onpointerenter?: (event: PointerEvent) => void
    onpointerleave?: (event: PointerEvent) => void
  } = $props()
</script>

<Popover.Portal>
  <Popover.Content
    {sideOffset}
    {align}
    {side}
    {customAnchor}
    {style}
    class={cn('z-50 rounded-lg border border-edge bg-raised text-base shadow-popover', className)}
    {...rest}
  >
    {#if children}{@render children()}{/if}
  </Popover.Content>
</Popover.Portal>
