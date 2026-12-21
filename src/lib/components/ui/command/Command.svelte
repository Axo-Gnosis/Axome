<script lang="ts">
  import { Command } from 'bits-ui'
  import { cn } from '$lib/utils/cn'
  import type { Snippet } from 'svelte'

  let {
    class: className,
    value = $bindable(''),
    children,
    ...rest
  }: {
    class?: string
    value?: string
    children?: Snippet
    onValueChange?: (value: string) => void
    shouldFilter?: boolean
    filter?: (value: string, search: string, keywords?: string[]) => number
    loop?: boolean
    label?: string
    vimBindings?: boolean
    onkeydown?: (event: KeyboardEvent) => void
  } = $props()
</script>

<!-- Hovering only tints (see commandItemVariants); the pointer never moves the selection. -->
<Command.Root
  bind:value
  disablePointerSelection
  class={cn('flex h-full w-full flex-col overflow-hidden rounded-xl bg-raised', className)}
  {...rest}
>
  {#if children}{@render children()}{/if}
</Command.Root>
