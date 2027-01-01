<!--
  @component
  PickerFooter — the bottom line of every picker: what Enter acts on, the keys, then the
  buttons. A status (an error, "Opening homelab…") takes the target's place, so nothing
  above the list ever moves.

  @param status - replaces the target while set
  @param hints - the keys that work right now
  @param target - what Enter acts on
  @param actions - the buttons, primary last
-->
<script lang="ts" module>
  export interface PickerStatus {
    text: string
    tone: 'danger' | 'muted'
  }
</script>

<script lang="ts">
  import { PaletteHints, type PaletteHint } from '$lib/components/ui/command'
  import { cn } from '$lib/utils/cn'
  import type { Snippet } from 'svelte'

  let {
    status = null,
    hints = [],
    target,
    actions
  }: {
    status?: PickerStatus | null
    hints?: readonly PaletteHint[]
    target?: Snippet
    actions?: Snippet
  } = $props()
</script>

<div
  data-slot="picker-footer"
  class="flex h-10 shrink-0 items-center gap-3 border-t border-edge bg-surface/60 px-3 text-xs text-muted"
>
  {#if status}
    <span
      role="status"
      class={cn('min-w-0 truncate', status.tone === 'danger' ? 'text-danger' : 'text-muted')}
      title={status.text}>{status.text}</span
    >
  {:else if target}
    <span class="min-w-0 truncate">{@render target()}</span>
  {/if}
  <div class="ms-auto flex shrink-0 items-center gap-3">
    <div class="flex items-center gap-3 max-md:hidden touch:hidden">
      <PaletteHints {hints} />
    </div>
    {#if actions}<div class="flex items-center gap-1.5">{@render actions()}</div>{/if}
  </div>
</div>
