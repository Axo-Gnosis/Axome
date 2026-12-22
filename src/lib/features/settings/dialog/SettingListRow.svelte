<!--
  @component
  SettingListRow — one entry of a SettingList: its name first, its controls after.
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import type { Snippet } from 'svelte'

  let { class: className, children }: { class?: string; children: Snippet } = $props()
</script>

<div data-slot="setting-list-row" class={cn('flex min-h-10 items-center gap-2.5 px-3 py-1.5', className)}>
  {@render children()}
</div>
