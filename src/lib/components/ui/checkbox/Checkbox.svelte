<!--
  @component
  Checkbox — bits-ui wrapper with Axome design tokens.

  Renders a 14×14 square with an accent fill when checked and a
  Hugeicons check glyph. Use inside a <label> or pair with a sibling
  span for the label text.
-->

<script lang="ts">
  import { Checkbox } from 'bits-ui'
  import { cn } from '$lib/utils/cn'
  import { checkboxBoxVariants, checkboxGlyph } from './CheckboxIndicator.svelte'

  let {
    checked = $bindable(false),
    indeterminate = $bindable(false),
    disabled = false,
    class: className,
    onCheckedChange,
    ...rest
  }: {
    checked?: boolean
    indeterminate?: boolean
    disabled?: boolean
    class?: string
    onCheckedChange?: (v: boolean) => void
    [key: string]: unknown
  } = $props()
</script>

<Checkbox.Root
  data-slot="checkbox"
  bind:checked
  bind:indeterminate
  {disabled}
  {onCheckedChange}
  class={cn(
    checkboxBoxVariants(),
    'hover:border-accent focus-visible:shadow-focus-ring focus-visible:outline-none',
    'disabled:pointer-events-none disabled:opacity-50',
    className
  )}
  {...rest}
>
  {#snippet children({ checked: c, indeterminate: i })}
    {@render checkboxGlyph(c, i)}
  {/snippet}
</Checkbox.Root>
