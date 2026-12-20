<script lang="ts">
  import type { Snippet } from 'svelte'
  import { cn } from '$lib/utils/cn'
  import PanelHeader from './PanelHeader.svelte'

  let {
    title,
    titleExtra,
    actions,
    on = 'ground',
    tone = 'default',
    compact = false
  }: {
    title: string
    titleExtra?: Snippet
    actions?: Snippet
    on?: 'ground' | 'surface'
    tone?: 'default' | 'warning'
    compact?: boolean
  } = $props()
</script>

<PanelHeader
  class={cn('pr-1.5 pl-2.5', on === 'surface' ? 'bg-surface' : 'bg-ground', compact && 'h-7 min-h-7 border-b-0')}
>
  {#snippet left()}
    <span
      class={cn(
        'min-w-0 truncate text-xs font-semibold tracking-wide uppercase',
        tone === 'warning' ? 'text-warning' : 'text-muted'
      )}
      {title}>{title}</span
    >
    {#if titleExtra}{@render titleExtra()}{/if}
  {/snippet}
  {#snippet right()}
    {#if actions}<div class="flex items-center gap-0.5">{@render actions()}</div>{/if}
  {/snippet}
</PanelHeader>
