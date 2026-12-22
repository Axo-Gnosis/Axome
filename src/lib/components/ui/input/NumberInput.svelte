<!--
  @component
  NumberInput: number input with its unit inside the field, at the trailing edge.
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import Input from './Input.svelte'
  import type { HTMLInputAttributes } from 'svelte/elements'

  let {
    class: className,
    value = $bindable(''),
    ref = $bindable<HTMLInputElement | null>(null),
    unit,
    ...rest
  }: Omit<HTMLInputAttributes, 'value' | 'type'> & {
    class?: string
    value?: string | number
    ref?: HTMLInputElement | null
    /** Short unit shown after the number, e.g. px, ms, tokens. */
    unit?: string
  } = $props()
</script>

<div data-slot="number-input" class={cn('relative w-28 shrink-0', className)}>
  <Input
    bind:value
    bind:ref
    type="number"
    style={unit ? `padding-right: calc(${unit.length}ch + 1.25rem)` : undefined}
    {...rest}
  />
  {#if unit}
    <span class="pointer-events-none absolute top-1/2 right-2.5 -translate-y-1/2 text-sm text-subtle">{unit}</span>
  {/if}
</div>
