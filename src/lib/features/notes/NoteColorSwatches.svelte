<!--
  @component
  NoteColorSwatches. One round swatch per note colour, plus "none"; the current one is ringed.
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import type { NoteColor } from '$lib/types/backend'
  import { NOTE_COLORS, noteSwatchClass } from './visual'

  let {
    value,
    disabled = false,
    onPick
  }: { value: NoteColor | null; disabled?: boolean; onPick: (color: NoteColor | null) => void } = $props()

  const choices = [null, ...(Object.keys(NOTE_COLORS) as NoteColor[])]
</script>

<div class="flex items-center gap-1.5 px-2 py-1">
  {#each choices as color (color ?? 'none')}
    <button
      type="button"
      aria-label={color ? NOTE_COLORS[color].label : 'No colour'}
      aria-pressed={value === color}
      {disabled}
      class={cn(
        'size-4 rounded-full border border-edge-strong transition-shadow focus-visible:shadow-focus-ring focus-visible:outline-none disabled:opacity-50',
        noteSwatchClass(color),
        value === color && 'ring-2 ring-fg ring-offset-1 ring-offset-raised'
      )}
      onclick={() => onPick(color)}
    ></button>
  {/each}
</div>
