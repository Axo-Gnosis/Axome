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
    'aria-label'?: string
    /** Called when the popover would focus its first focusable child; prevent it to focus something else. */
    onOpenAutoFocus?: (event: Event) => void
    /** Called when the popover closes and would restore focus to its trigger. */
    onCloseAutoFocus?: (event: Event) => void
    /** Called for a press or focus outside; prevent it to keep the popover open. */
    onInteractOutside?: (event: PointerEvent) => void
    /** `ignore` keeps the popover open while it runs something that must not be abandoned. */
    interactOutsideBehavior?: 'close' | 'ignore'
    escapeKeydownBehavior?: 'close' | 'ignore'
    onkeydown?: (event: KeyboardEvent & { currentTarget: EventTarget & HTMLDivElement }) => void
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
