<!-- Compact split-pane tab button with clean active state and hover close control. -->
<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import { Cancel01Icon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import type { Snippet } from 'svelte'
  import type { HTMLButtonAttributes } from 'svelte/elements'

  type CloseEvent = MouseEvent | KeyboardEvent

  let {
    active = false,
    leading,
    onClose,
    onauxclick,
    class: className,
    children,
    ...rest
  }: HTMLButtonAttributes & {
    active?: boolean
    leading?: Snippet
    onClose?: (event: CloseEvent) => void | Promise<void>
    class?: string
    children?: Snippet
  } = $props()

  function handleClose(event: CloseEvent) {
    event.stopPropagation()
    if (onClose) void onClose(event)
  }
</script>

<button
  type="button"
  class={cn(
    'group relative flex h-full shrink-0 cursor-pointer items-center gap-1.5 border-r border-edge/50 pr-1.5 pl-2.5 text-xs focus-visible:shadow-focus-ring focus-visible:outline-none',
    active ? 'bg-ground text-bright' : 'bg-transparent text-muted hover:bg-fg/6 hover:text-fg',
    !onClose && 'pr-2.5',
    className
  )}
  role="tab"
  aria-selected={active}
  onauxclick={(event) => onauxclick?.(event)}
  {...rest}
>
  {#if leading}{@render leading()}{/if}
  {#if children}{@render children()}{/if}
  {#if onClose}
    <span
      class={cn(
        'flex size-5 shrink-0 items-center justify-center rounded-sm text-muted hover:bg-fg/10 hover:text-bright focus-visible:opacity-100 focus-visible:shadow-focus-ring focus-visible:outline-none',
        active ? 'opacity-70 group-hover:opacity-100' : 'opacity-0 group-hover:opacity-100 touch:opacity-70'
      )}
      role="button"
      tabindex="0"
      aria-label="Close tab"
      title="Close"
      onclick={handleClose}
      onkeydown={(event) => (event.key === 'Enter' || event.key === ' ') && handleClose(event)}
    >
      <Icon icon={Cancel01Icon} size={12} />
    </span>
  {/if}
</button>
