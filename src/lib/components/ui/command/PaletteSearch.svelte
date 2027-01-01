<script lang="ts" module>
  import { tv } from 'tailwind-variants'

  export const paletteSearchInputVariants = tv({
    base: 'flex h-10 min-w-0 w-full bg-transparent py-3 text-sm text-fg outline-none placeholder:text-muted disabled:cursor-not-allowed disabled:opacity-50 max-md:text-xl'
  })
</script>

<script lang="ts">
  import { IconButton } from '$lib/components/ui/button'
  import { cn } from '$lib/utils/cn'
  import { Cancel01Icon, Search01Icon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import type { Snippet } from 'svelte'
  import type { HTMLAttributes } from 'svelte/elements'

  let {
    class: className,
    onClose,
    children,
    ...rest
  }: Omit<HTMLAttributes<HTMLDivElement>, 'children'> & {
    onClose?: () => void
    children?: Snippet<[inputClass: string]>
  } = $props()
</script>

<div
  data-slot="palette-search"
  class={cn('flex shrink-0 items-center gap-2 border-b border-edge px-3 focus-within:border-accent', className)}
  {...rest}
>
  <Icon icon={Search01Icon} class="size-4 shrink-0 text-muted" aria-hidden="true" />
  {#if children}{@render children(paletteSearchInputVariants())}{/if}
  {#if onClose}
    <IconButton size="md" tooltip="Close" class="shrink-0" onclick={onClose}>
      <Icon icon={Cancel01Icon} size={14} />
    </IconButton>
  {/if}
</div>
