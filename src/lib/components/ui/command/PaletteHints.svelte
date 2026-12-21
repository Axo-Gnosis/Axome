<script lang="ts" module>
  export interface PaletteHint {
    keys: readonly string[]
    label: string
  }
</script>

<script lang="ts">
  import { Kbd } from '$lib/components/ui/kbd'

  let { hints }: { hints: readonly PaletteHint[] } = $props()
</script>

{#each hints as hint (hint.label + hint.keys.join('+'))}
  <span class="flex items-center gap-1.5 whitespace-nowrap">
    {#each hint.keys as key, index (index)}<Kbd>{key}</Kbd>{/each}
    {hint.label}
  </span>
{/each}
