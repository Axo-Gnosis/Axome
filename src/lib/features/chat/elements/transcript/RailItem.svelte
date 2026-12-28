<!--
  @component
  RailItem — one entry on a work block's rail. Draws segmented upper/lower rail lines
  around its transparent icon node so themed chat backgrounds show through cleanly.
  Nested entries (inside a tool group's sub-list) have no node or rail line.
-->

<script lang="ts">
  import type { Snippet } from 'svelte'
  import type { StatusTone } from '$lib/components/ui/status-dot'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'

  let {
    icon,
    tone = 'idle',
    nested = false,
    viewId,
    children
  }: {
    icon?: IconData
    tone?: StatusTone
    nested?: boolean
    viewId?: string
    children: Snippet
  } = $props()
</script>

<div
  data-slot="rail-item"
  data-view-id={viewId}
  class={cn('group/rail-item relative min-w-0', nested ? 'pl-0' : 'pl-6')}
>
  {#if !nested}
    <span
      aria-hidden="true"
      class="pointer-events-none absolute -top-0.5 left-1.75 h-1.5 w-px bg-edge group-first/rail-item:hidden"
    ></span>
    <span aria-hidden="true" class="absolute top-1 left-0 flex h-4 w-3.75 items-center justify-center">
      {#if icon}
        <Icon
          {icon}
          size={12}
          class={tone === 'working' ? 'text-accent' : tone === 'danger' ? 'text-danger' : 'text-muted'}
        />
      {:else}
        <span class="size-1 rounded-full bg-muted"></span>
      {/if}
    </span>
    <span
      aria-hidden="true"
      class="pointer-events-none absolute top-5 bottom-0 left-1.75 w-px bg-edge group-last/rail-item:hidden"
    ></span>
  {/if}
  {@render children()}
</div>
