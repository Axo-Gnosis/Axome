<script lang="ts">
  import type { Snippet } from 'svelte'
  import { cn } from '$lib/utils/cn'
  import PanelHeader from './PanelHeader.svelte'

  let {
    title,
    titleExtra,
    actions,
    on = 'ground',
    compact = false,
    class: className
  }: {
    title: string
    titleExtra?: Snippet
    actions?: Snippet
    on?: 'ground' | 'surface'
    compact?: boolean
    class?: string
  } = $props()
</script>

<PanelHeader
  class={cn(
    'pr-1.5 pl-2.5',
    on === 'surface' ? 'bg-surface' : 'bg-ground',
    compact && 'h-7 min-h-7 border-b-0',
    className
  )}
>
  {#snippet left()}
    <span class="min-w-0 truncate text-xs font-semibold tracking-wide text-muted uppercase" {title}>{title}</span>
    {#if titleExtra}{@render titleExtra()}{/if}
  {/snippet}
  {#snippet right()}
    {#if actions}<div class="flex items-center gap-0.5">{@render actions()}</div>{/if}
  {/snippet}
</PanelHeader>
