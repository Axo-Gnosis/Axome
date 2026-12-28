<!--
  @component
  GitCommitRow: reusable commit row with graph or compact branch-history chrome.
  Must render inside a GitCommitList, which owns the shared tooltip and
  context menu.

  @param commit - commit metadata shown in the row and tooltip.
  @param graphColor - lane or branch color used for node and ref badges.
  @param render - optional graph render data. Omit for compact history rows.
  @param showRefs - whether ref badges appear inline after the message.
-->

<script lang="ts">
  import type { GraphCommit } from '$lib/types/backend'
  import type { RowRender } from '$lib/features/git/graph'
  import { SWIMLANE_HEIGHT } from '$lib/features/git/graph'
  import type { CommitTooltipTether } from './GitCommitList.svelte'
  import * as Tooltip from '$lib/components/ui/tooltip'

  let {
    commit,
    graphColor,
    render = null,
    active = false,
    showRefs = true,
    indent = 0,
    onRowClick,
    onPrefetch,
    tether
  }: {
    tether: CommitTooltipTether
    commit: GraphCommit
    graphColor: string
    render?: RowRender | null
    active?: boolean
    showRefs?: boolean
    indent?: number
    onRowClick?: (hash: string) => void
    onPrefetch?: (hash: string) => void
  } = $props()

  let refs = $derived(commit.refs)
  let payload = $derived({ commit, graphColor })
</script>

<Tooltip.Trigger
  {tether}
  {payload}
  type="button"
  class="group flex w-full items-center border-0 border-t border-edge/30 bg-transparent p-0 text-left hover:bg-surface focus-visible:shadow-focus-ring focus-visible:outline-none {active
    ? 'bg-surface'
    : ''}"
  style="height: {SWIMLANE_HEIGHT}px; padding-left: {indent}px"
  aria-label={commit.message}
  data-commit-hash={commit.hash}
  onclick={() => onRowClick?.(commit.hash)}
  onmouseenter={() => onPrefetch?.(commit.hash)}
  onfocus={() => onPrefetch?.(commit.hash)}
>
  {#if render}
    <svg class="shrink-0" width={render.width} height={SWIMLANE_HEIGHT} viewBox="0 0 {render.width} {SWIMLANE_HEIGHT}">
      {#each render.paths as p, pathIndex (pathIndex)}
        <path d={p.d} stroke={p.color} fill="none" stroke-width="1" stroke-linecap="round" />
      {/each}
      <circle
        cx={render.circle.cx}
        cy={render.circle.cy}
        r={render.circle.r}
        fill={render.circle.color}
        stroke="none"
      />
    </svg>
  {:else}
    <span class="sr-only">Commit</span>
  {/if}

  <div class="flex min-w-0 flex-1 items-center gap-1.5 pr-2">
    <span class="min-w-0 truncate text-sm text-fg">{commit.message}</span>
    {#if showRefs && refs.length > 0}
      <span
        class="ml-auto inline-flex max-w-24 shrink-0 items-center truncate rounded px-1 py-px font-mono text-2xs leading-tight"
        style="background: color-mix(in srgb, {graphColor} 20%, transparent); color: {graphColor}"
      >
        {refs[0].name}
      </span>
      {#each refs.slice(1) as ref (`${ref.kind}:${ref.name}`)}
        <span class="size-3 shrink-0 rounded-sm" style="background: color-mix(in srgb, {graphColor} 40%, transparent)"
        ></span>
      {/each}
    {/if}
  </div>
</Tooltip.Trigger>
