<!--
  @component
  CheckboxIndicator — the checkbox box and glyph without a control, for rows that are
  themselves the checkbox (`role="checkbox"`). Checkbox renders the same box and glyph.
-->

<script lang="ts" module>
  import { tv } from 'tailwind-variants'
  import { CheckIcon, MinusIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'

  export const checkboxBoxVariants = tv({
    base: [
      'inline-flex size-[14px] shrink-0 items-center justify-center rounded-sm border border-edge bg-surface text-on-accent transition-colors',
      'data-[state=checked]:border-accent data-[state=checked]:bg-accent',
      'data-[state=indeterminate]:border-accent data-[state=indeterminate]:bg-accent'
    ]
  })

  export { checkboxGlyph }
</script>

<script lang="ts">
  import { cn } from '$lib/utils/cn'

  let {
    checked = false,
    indeterminate = false,
    class: className
  }: {
    checked?: boolean
    indeterminate?: boolean
    class?: string
  } = $props()
</script>

{#snippet checkboxGlyph(checked: boolean, indeterminate: boolean)}
  {#if indeterminate}
    <Icon icon={MinusIcon} size={10} strokeWidth={3} />
  {:else if checked}
    <Icon icon={CheckIcon} size={10} strokeWidth={3} />
  {/if}
{/snippet}

<span
  data-slot="checkbox-indicator"
  data-state={indeterminate ? 'indeterminate' : checked ? 'checked' : 'unchecked'}
  aria-hidden="true"
  class={cn(checkboxBoxVariants(), className)}
>
  {@render checkboxGlyph(checked, indeterminate)}
</span>
