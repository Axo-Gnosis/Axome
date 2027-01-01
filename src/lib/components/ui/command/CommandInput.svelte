<script lang="ts">
  import { Command } from 'bits-ui'
  import { cn } from '$lib/utils/cn'
  import PaletteSearch from './PaletteSearch.svelte'

  let {
    class: className,
    value = $bindable(''),
    ref = $bindable(null),
    onClose,
    ...rest
  }: Omit<Command.InputProps, 'child' | 'children'> & {
    onClose?: () => void
  } = $props()
</script>

<PaletteSearch {onClose}>
  {#snippet children(inputClass)}
    <Command.Input class={cn(inputClass, className)} bind:value bind:ref {...rest} />
  {/snippet}
</PaletteSearch>
