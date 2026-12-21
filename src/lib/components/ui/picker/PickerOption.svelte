<!--
  @component
  PickerOption — one fixed-height row of a picker list. Hovering only tints it; a click
  selects it and a double-click acts on it. Pressing never takes focus from the search field.

  @param id - DOM id, for the search field's aria-activedescendant
  @param selected - the row Enter acts on
  @param disabled - shown, but can't be selected or acted on
  @param onselect - single click
  @param onact - double click; omit where a click already does everything
-->
<script lang="ts">
  import { commandItemVariants } from '$lib/components/ui/command'
  import { cn } from '$lib/utils/cn'
  import type { Snippet } from 'svelte'

  let {
    id,
    selected = false,
    disabled = false,
    class: className,
    onselect,
    onact,
    children
  }: {
    id?: string
    selected?: boolean
    disabled?: boolean
    class?: string
    onselect?: () => void
    onact?: () => void
    children?: Snippet
  } = $props()
</script>

<!-- h-7 = 28px = PICKER_ROW_HEIGHT_PX, so virtual lists and paging count by one height. -->
<button
  type="button"
  role="option"
  {id}
  tabindex="-1"
  aria-selected={selected}
  aria-disabled={disabled || undefined}
  data-selected={selected ? '' : undefined}
  data-disabled={disabled ? '' : undefined}
  class={cn(commandItemVariants(), 'h-7 w-full min-w-0 py-0 text-left', className)}
  onmousedown={(event) => event.preventDefault()}
  onclick={() => {
    if (!disabled) onselect?.()
  }}
  ondblclick={() => {
    if (!disabled) onact?.()
  }}
>
  {#if children}{@render children()}{/if}
</button>
