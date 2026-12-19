<script lang="ts" module>
  type GitSidebarTab = 'graph' | 'stashes' | 'branches' | 'tags' | 'worktrees'
  let gitSidebarTab = $state<GitSidebarTab>('graph')
</script>

<script lang="ts">
  import { createCommitDetails } from './commitDetails'
  import { computeGraph, computeRowRender, SWIMLANE_HEIGHT } from '$lib/features/git/graph'
  import { FixedHeightVirtualList } from '$lib/components/ui/virtual-list'
  import ChangedFilesTree from '$lib/features/git/ChangedFilesTree.svelte'
  import { openCommitDiff } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import GitStashList from '$lib/features/git/GitStashList.svelte'
  import GitBranches from '$lib/features/git/GitBranches.svelte'
  import GitWorktrees from '$lib/features/git/GitWorktrees.svelte'
  import GitTags from '$lib/features/git/GitTags.svelte'
  import GitCommitRow from '$lib/features/git/GitCommitRow.svelte'
  import GitCommitList from '$lib/features/git/GitCommitList.svelte'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { IconButton } from '$lib/components/ui/button'
  import { SidebarRow } from '$lib/components/ui/sidebar-row'
  import { Spinner } from '$lib/components/ui/progress'
  import {
    GitBranchPlusIcon,
    GitGraphIcon,
    ListTreeIcon,
    MoreHorizontalIcon,
    PackageIcon,
    Tag01Icon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'

  import * as branches from '$lib/features/git/branches.svelte'
  import { getGitGraph, getGraphHasMore, getStashCount, loadGraph, loadMoreGraph } from '$lib/features/git/state.svelte'
  import { tick, untrack } from 'svelte'

  let { folderPath }: { folderPath: string } = $props()

  let commits = $derived(getGitGraph(folderPath))
  // Keep the paint data with its row. A tooltip may still read its trigger
  // during teardown, after a new list has replaced the old indices.
  const rows = $derived(
    commits ? computeGraph(commits).map((row) => ({ commit: row.commit, render: computeRowRender(row) })) : []
  )
  let stashCount = $derived(getStashCount(folderPath))
  let branchEntry = $derived(branches.byFolder.get(folderPath))
  let loadingMore = $state(false)

  // Expanded commit state
  let expandedHash = $state<string | null>(null)
  const details = $derived(createCommitDetails(folderPath))
  // The one variable-height file disclosure sits between fixed-height lists.
  // Their shared wrapper resizes as it loads, so both windows remeasure.
  const split = $derived(expandedHash ? rows.findIndex((row) => row.commit.hash === expandedHash) + 1 : 0)
  const expandedDetail = $derived(expandedHash ? details.get(expandedHash) : null)

  $effect(() => {
    void loadGraph(folderPath)
  })

  // Graph changed: drop expansion and cached details for commits that no
  // longer exist (undo, rebase, folder switch).
  $effect(() => {
    const hashes = new Set(rows.map((row) => row.commit.hash))
    untrack(() => {
      if (expandedHash && !hashes.has(expandedHash)) expandedHash = null
      details.retain(hashes)
    })
  })

  let graph: HTMLDivElement | undefined = $state()
  let disclosure: HTMLDivElement | undefined = $state()

  async function toggleCommit(hash: string) {
    const focused = document.activeElement
    const moving =
      disclosure &&
      focused instanceof HTMLElement &&
      focused.dataset.commitHash === hash &&
      disclosure.compareDocumentPosition(focused) & Node.DOCUMENT_POSITION_FOLLOWING
    // A row following the old disclosure moves to the first virtual list.
    // Remove that disclosure's height from the viewport and restore tab focus.
    if (moving && disclosure && graph?.parentElement) graph.parentElement.scrollTop -= disclosure.offsetHeight
    expandedHash = expandedHash === hash ? null : hash
    if (expandedHash) details.prefetch(hash)
    if (moving) {
      await tick()
      if (document.activeElement === document.body) {
        graph?.querySelector<HTMLElement>(`[data-commit-hash="${CSS.escape(hash)}"]`)?.focus({ preventScroll: true })
      }
    }
  }

  async function loadMore() {
    if (loadingMore) return
    loadingMore = true
    try {
      await loadMoreGraph(folderPath)
    } finally {
      loadingMore = false
    }
  }

  /** Map branch names to their graph lane colors (first occurrence wins). */
  let branchColorMap = $derived.by(() => {
    const map = new Map<string, string>()
    for (const row of rows) {
      for (const ref of row.commit.refs) {
        if (!map.has(ref.name)) map.set(ref.name, row.render.circle.color)
      }
    }
    return map
  })
</script>

<div class="flex h-full flex-col text-base">
  <div class="flex shrink-0 items-center justify-between px-2.5 py-1.5">
    <span class="inline-flex items-center gap-1.5 text-xs font-semibold tracking-wide text-muted uppercase">
      <span>
        {gitSidebarTab === 'graph'
          ? 'Graph'
          : gitSidebarTab === 'stashes'
            ? `Stashes${stashCount > 0 ? ` (${stashCount})` : ''}`
            : gitSidebarTab === 'branches'
              ? 'Branches'
              : gitSidebarTab === 'tags'
                ? 'Tags'
                : 'Worktrees'}
      </span>
      {#if gitSidebarTab === 'branches' && branchEntry?.fetching}
        <Spinner size={11} class="text-muted" label="Fetching branches" />
      {/if}
    </span>
    <div class="flex items-center gap-0.5">
      <IconButton tooltip="Commit graph" active={gitSidebarTab === 'graph'} onclick={() => (gitSidebarTab = 'graph')}>
        <Icon icon={GitGraphIcon} size={13} />
      </IconButton>
      <IconButton
        tooltip="Stashes{stashCount > 0 ? ` (${stashCount})` : ''}"
        active={gitSidebarTab === 'stashes'}
        onclick={() => (gitSidebarTab = 'stashes')}
      >
        <Icon icon={PackageIcon} size={13} />
      </IconButton>
      <IconButton tooltip="Branches" active={gitSidebarTab === 'branches'} onclick={() => (gitSidebarTab = 'branches')}>
        <Icon icon={GitBranchPlusIcon} size={13} />
      </IconButton>
      <IconButton tooltip="Tags" active={gitSidebarTab === 'tags'} onclick={() => (gitSidebarTab = 'tags')}>
        <Icon icon={Tag01Icon} size={13} />
      </IconButton>
      <IconButton
        tooltip="Worktrees"
        active={gitSidebarTab === 'worktrees'}
        onclick={() => (gitSidebarTab = 'worktrees')}
      >
        <Icon icon={ListTreeIcon} size={13} />
      </IconButton>
    </div>
  </div>

  {#if gitSidebarTab === 'graph'}
    {#if commits === null}
      <!-- First load in flight; rows arrive from the store. -->
    {:else if rows.length === 0}
      <div class="px-2.5 py-2 text-sm text-subtle">No commits found.</div>
    {:else}
      <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
        <GitCommitList {folderPath} {commits} {details} class="flex-1 overflow-y-auto">
          {#snippet children(tether)}
            {#snippet commitRow(row: (typeof rows)[number])}
              {@const r = row.render}
              {@const isExpanded = expandedHash === row.commit.hash}

              <GitCommitRow
                commit={row.commit}
                render={r}
                graphColor={r.circle.color}
                active={isExpanded}
                onRowClick={toggleCommit}
                {tether}
                onPrefetch={details.prefetch}
              />
            {/snippet}
            <div bind:this={graph}>
              <FixedHeightVirtualList
                items={split ? rows.slice(0, split) : rows}
                rowHeight={SWIMLANE_HEIGHT}
                row={commitRow}
                threshold={0}
                key={(row) => row.commit.hash}
              />
              {#if split}
                {@const row = rows[split - 1]}
                <div bind:this={disclosure} class="border-t border-edge/30 bg-surface py-1">
                  {#key expandedHash}
                    {#if !expandedDetail}
                      <div class="px-4 py-1.5 text-xs text-subtle">Loading files...</div>
                    {:else}
                      {@const detail = expandedDetail}
                      <ChangedFilesTree
                        files={detail.files}
                        open={(path) =>
                          openCommitDiff(folderPath, row.commit.hash, detail.short_hash, detail.message, path)}
                      />
                    {/if}
                  {/key}
                </div>
                <FixedHeightVirtualList
                  items={rows.slice(split)}
                  rowHeight={SWIMLANE_HEIGHT}
                  row={commitRow}
                  threshold={0}
                  key={(row) => row.commit.hash}
                />
              {/if}
            </div>
            {#if getGraphHasMore(folderPath)}
              <SidebarRow density="compact" tone="muted" disabled={loadingMore} onclick={() => void loadMore()}>
                <Icon icon={MoreHorizontalIcon} size={13} />
                <span>{loadingMore ? 'Loading…' : 'Load More'}</span>
              </SidebarRow>
            {/if}
          {/snippet}
        </GitCommitList>
      </Tooltip.Provider>
    {/if}
  {:else if gitSidebarTab === 'stashes'}
    <GitStashList {folderPath} {branchColorMap} />
  {:else if gitSidebarTab === 'branches'}
    <GitBranches {folderPath} {branchColorMap} />
  {:else if gitSidebarTab === 'tags'}
    <GitTags {folderPath} />
  {:else}
    <GitWorktrees {folderPath} />
  {/if}
</div>
