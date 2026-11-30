<script lang="ts">
  import type { Snippet } from 'svelte'
  import { cn } from '$lib/utils/cn'
  import SidebarHeader from './SidebarHeader.svelte'

  let {
    title,
    titleExtra,
    headerActions,
    on = 'ground',
    border = true,
    children
  }: {
    title: string
    titleExtra?: Snippet
    headerActions?: Snippet
    on?: 'ground' | 'surface'
    border?: boolean
    children?: Snippet
  } = $props()
</script>

<section data-slot="sidebar-division" aria-label={title} class={cn(border && 'border-t border-edge')}>
  <SidebarHeader {title} {titleExtra} actions={headerActions} {on} />
  <div data-slot="sidebar-division-body">
    {#if children}{@render children()}{/if}
  </div>
</section>
