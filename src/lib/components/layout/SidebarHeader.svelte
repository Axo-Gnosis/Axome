<script lang="ts">
  import type { Snippet } from 'svelte'
  import PanelHeader from './PanelHeader.svelte'

  let {
    title,
    titleExtra,
    actions,
    on = 'ground'
  }: {
    title: string
    titleExtra?: Snippet
    actions?: Snippet
    on?: 'ground' | 'surface'
  } = $props()
</script>

<PanelHeader class="pr-1.5 pl-2.5 {on === 'surface' ? 'bg-surface' : 'bg-ground'}">
  {#snippet left()}
    <span class="min-w-0 truncate text-xs font-semibold tracking-wide text-muted uppercase" {title}>{title}</span>
    {#if titleExtra}{@render titleExtra()}{/if}
  {/snippet}
  {#snippet right()}
    {#if actions}<div class="flex items-center gap-0.5">{@render actions()}</div>{/if}
  {/snippet}
</PanelHeader>
