<script lang="ts">
  import { Kbd } from '$lib/components/ui/kbd'
  import PaletteHints, { type PaletteHint } from './PaletteHints.svelte'

  let { hints = [] }: { hints?: readonly PaletteHint[] } = $props()

  const allHints = $derived<readonly PaletteHint[]>([{ keys: ['↑', '↓'], label: 'navigate' }, ...hints])
</script>

<div
  data-slot="palette-footer"
  class="flex shrink-0 items-center justify-between gap-4 border-t border-edge bg-surface/60 px-3 py-2 text-xs text-muted max-md:hidden touch:hidden"
>
  <div class="flex flex-wrap items-center gap-x-3 gap-y-1.5">
    <PaletteHints hints={allHints} />
  </div>
  <span class="flex shrink-0 items-center gap-1.5"><Kbd>Esc</Kbd>close</span>
</div>
