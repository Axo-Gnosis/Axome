<!--
  @component
  SettingList — the bordered list settings pages share: one row per entry, and
  an optional `add` row as its last line.

  @param add - controls that add an entry
-->

<script lang="ts">
  import type { Snippet } from 'svelte'

  let { children, add }: { children?: Snippet; add?: Snippet } = $props()
</script>

<div
  data-slot="setting-list"
  class="flex flex-col divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-surface"
>
  {#if children}{@render children()}{/if}
  {#if add}<div class="flex flex-wrap items-center gap-2 bg-ground p-2">{@render add()}</div>{/if}
</div>
