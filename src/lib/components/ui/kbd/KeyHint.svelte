<!--
  @component
  KeyHint — a key named inline, unboxed: inside a button beside its label, or in a line of hints.
  Use `Kbd` when the key stands alone as a chip.
-->
<script lang="ts">
  import { cn } from '$lib/utils/cn'

  let { keys, class: className }: { keys: string; class?: string } = $props()
</script>

<kbd data-slot="key-hint" class={cn('font-mono text-2xs font-normal text-muted', className)}>{keys}</kbd>
