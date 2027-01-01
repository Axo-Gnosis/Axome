<!--
  @component
  GitBranches: local + remote branch list with branch actions.
-->

<script lang="ts" module>
  import { treeIndent, treeIndentValue } from '$lib/components/ui/tree-indent'
  import { SidebarNote, SidebarRow, sidebarRowVariants } from '$lib/components/ui/sidebar-row'

  const BRANCH_HISTORY_PAGE_SIZE = 5
</script>

<script lang="ts">
  import { displayLocation } from '$lib/features/machines/state.svelte'
  import { backend } from '$lib/api/backend'
  import { IconButton, iconButtonVariants } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { untrack } from 'svelte'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import BranchListStatus from './dialogs/BranchListStatus.svelte'
  import { SearchInput } from '$lib/components/ui/input'
  import * as branches from '$lib/features/git/branches.svelte'
  import AheadBehindBadge from '$lib/features/git/AheadBehindBadge.svelte'
  import { openFolder } from '$lib/features/workbench/state.svelte'
  import { openRangeDiff } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import {
    addRemote,
    checkoutRef,
    checkoutTo,
    createTag,
    deleteMergedBranches,
    fastForwardBranch,
    fetchFolder,
    publishBranch,
    pullFolder,
    pushFolder,
    rebaseCurrentOnto,
    removeRemote,
    renameRemote,
    setRemoteUrl,
    unsetUpstream
  } from '$lib/features/git/actions.svelte'
  import { getGitSummary } from '$lib/features/git/state.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { groupBySlash, type BranchTreeNode } from '$lib/utils/git/branchHierarchy'
  import { basename } from '$lib/utils/paths'
  import { localNameForRemoteRef } from '$lib/features/git/gitRefs'
  import GitCommitRow from '$lib/features/git/GitCommitRow.svelte'
  import GitCommitList from '$lib/features/git/GitCommitList.svelte'
  import { GRAPH_COLORS } from '$lib/features/git/graph'
  import { openGitDialog } from './dialogs/host.svelte'
  import {
    ArrowDownZeroOneIcon,
    ArrowDownAZIcon,
    ArrowUpFromLineIcon,
    ArrowDownToLineIcon,
    CheckIcon,
    ClipboardIcon,
    Clock01Icon,
    CloudIcon,
    CloudOffIcon,
    CloudUploadIcon,
    FolderOpenIcon,
    GitBranchIcon,
    GitCompareIcon,
    GitMergeIcon,
    GitPullRequestIcon,
    ListIcon,
    ListTreeIcon,
    MoreHorizontalIcon,
    PencilIcon,
    PlusIcon,
    RefreshCwIcon,
    RefreshIcon,
    Tag01Icon,
    Delete02Icon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import type { BranchSummary, GitWorktreeCheckout, GraphCommit } from '$lib/types/backend'
  import { createCommitDetails } from './commitDetails'
  import { formatFullDate, timeAgo } from '$lib/utils/date'
  import { SvelteMap } from 'svelte/reactivity'

  let {
    folderPath,
    branchColorMap
  }: {
    folderPath: string
    branchColorMap?: Map<string, string>
  } = $props()

  let entry = $derived(branches.byFolder.get(folderPath))
  let summary = $derived(getGitSummary(folderPath))
  let prefs = $derived(entry?.prefs)

  let search = $state('')

  type BranchHistoryEntry = {
    commits: GraphCommit[]
    limit: number
    loading: boolean
    exhausted: boolean
    error: string | null
  }

  let expandedBranch = $state<string | null>(null)
  let historyByBranch = new SvelteMap<string, BranchHistoryEntry>()
  const details = $derived(createCommitDetails(folderPath))

  // Mount: load entry. Don't depend on `entry` here; the load
  // populates it.
  $effect(() => {
    const path = folderPath
    untrack(() => void branches.loadFor(path))
  })

  async function runFetch() {
    try {
      await branches.fetchBranches(folderPath)
    } catch (e) {
      console.error('Fetch failed:', e)
    }
  }

  // SORT + FILTER //

  function compareDate(a: BranchSummary, b: BranchSummary) {
    return new Date(b.tip.date).getTime() - new Date(a.tip.date).getTime()
  }

  function compareAlpha(a: BranchSummary, b: BranchSummary) {
    return a.name.localeCompare(b.name)
  }

  function matchesSearch(branch: BranchSummary, q: string): boolean {
    if (!q) return true
    return branch.name.toLowerCase().includes(q)
  }

  let filtered = $derived.by(() => {
    if (!entry)
      return { current: null as BranchSummary | null, locals: [] as BranchSummary[], remotes: [] as BranchSummary[] }
    const q = search.trim().toLowerCase()
    const sorter = prefs?.sort === 'alpha' ? compareAlpha : compareDate
    let current: BranchSummary | null = null
    const locals: BranchSummary[] = []
    const remotes: BranchSummary[] = []
    for (const b of entry.list) {
      if (!matchesSearch(b, q)) continue
      if (b.isCurrent) current = b
      else if (b.kind === 'local') locals.push(b)
      else remotes.push(b)
    }
    locals.sort(sorter)
    remotes.sort(sorter)
    return { current, locals, remotes }
  })

  let localTree = $derived.by(() => {
    if (prefs?.layout !== 'tree') return null
    return groupBySlash(filtered.locals)
  })

  // MUTATIONS //

  function toggleLayout() {
    branches.setLayout(folderPath, prefs?.layout === 'tree' ? 'list' : 'tree')
  }

  function toggleSort() {
    branches.setSort(folderPath, prefs?.sort === 'alpha' ? 'date' : 'alpha')
  }

  function toggleShowRemote() {
    branches.setShowRemote(folderPath, !prefs?.showRemote)
  }

  function graphColor(branch: BranchSummary): string | null {
    return branchColorMap?.get(branch.name) ?? (branch.upstream ? branchColorMap?.get(branch.upstream) : null) ?? null
  }

  function branchColor(branch: BranchSummary): string {
    return graphColor(branch) ?? GRAPH_COLORS[0]
  }

  async function loadBranchHistory(branch: BranchSummary, limit: number) {
    const requestLimit = limit + 1
    const existing = historyByBranch.get(branch.name)
    historyByBranch.set(branch.name, {
      commits: existing?.commits ?? [],
      limit,
      loading: true,
      exhausted: existing?.exhausted ?? false,
      error: null
    })

    try {
      const path = folderPath
      const commits = await backend.git.getBranchCommits(path, branch.name, requestLimit)
      if (path !== folderPath) return
      historyByBranch.set(branch.name, {
        commits: commits.slice(0, limit),
        limit,
        loading: false,
        exhausted: commits.length <= limit,
        error: null
      })
    } catch (e) {
      historyByBranch.set(branch.name, {
        commits: existing?.commits ?? [],
        limit,
        loading: false,
        exhausted: existing?.exhausted ?? false,
        error: getErrorMessage(e)
      })
    }
  }

  function toggleBranchHistory(branch: BranchSummary) {
    if (expandedBranch === branch.name) {
      expandedBranch = null
      return
    }
    expandedBranch = branch.name
    const existing = historyByBranch.get(branch.name)
    if (!existing) void loadBranchHistory(branch, BRANCH_HISTORY_PAGE_SIZE)
  }

  // Currently checked-out branch. Used for merge / rebase target labels.
  let currentName = $derived(entry?.list.find((b) => b.isCurrent)?.name ?? '')

  function openCreateDialog(base?: string) {
    // No explicit base: the dialog reads the current branch from the fresh list, not this possibly cached one.
    openGitDialog({ kind: 'create_branch', folderPath, base: base ?? null })
  }

  function openCreateWorktreeDialog(branch: BranchSummary) {
    const checkout: GitWorktreeCheckout =
      branch.kind === 'local' && !branch.isCurrent && branch.worktreePath === null
        ? { kind: 'existing_branch', name: branch.name }
        : { kind: 'new_branch', name: '', base: branch.name }
    openGitDialog({ kind: 'create_worktree', folderPath, checkout })
  }

  function openRenameDialog(branch: BranchSummary) {
    openGitDialog({ kind: 'rename_branch', folderPath, branch: branch.name })
  }

  function openDeleteDialog(branch: BranchSummary) {
    openGitDialog({ kind: 'delete_branch', folderPath, branch })
  }

  function openUpstreamDialog(branch: BranchSummary) {
    const suggestions = entry?.list.filter((b) => b.kind === 'remote').map((b) => b.name) ?? []
    const initialUpstream = suggestions.find((s) => s.endsWith(`/${branch.name}`)) ?? suggestions[0] ?? ''
    openGitDialog({ kind: 'set_upstream', folderPath, branch: branch.name, initialUpstream })
  }

  function openMergeDialog(branch: BranchSummary) {
    openGitDialog({ kind: 'merge', folderPath, source: branch.name, current: currentName })
  }

  function compareWithHead(branch: BranchSummary) {
    void openRangeDiff(folderPath, { rev: branch.name, label: branch.name }, { rev: 'HEAD', label: 'HEAD' })
  }

  // Smart action: smartAction(branch) returns push / pull / fetch /
  // disabled depending on counters and upstream availability.
  type SmartAction = { kind: 'push' | 'pull' | 'fetch' | 'disabled'; label: string }

  function smartAction(branch: BranchSummary): SmartAction {
    if (branch.kind === 'remote') return { kind: 'disabled', label: 'Remote-only branch' }
    if (!branch.upstream) return { kind: 'disabled', label: 'No upstream configured' }
    if (branch.behind > 0 && branch.ahead === 0) return { kind: 'pull', label: `Pull (${branch.behind})` }
    if (branch.ahead > 0 && branch.behind === 0) return { kind: 'push', label: `Push (${branch.ahead})` }
    return { kind: 'fetch', label: 'Fetch' }
  }

  async function runSmartAction(branch: BranchSummary) {
    const action = smartAction(branch)
    if (action.kind === 'disabled') return
    if (action.kind === 'push') {
      await pushFolder(folderPath, branch.name)
    } else if (action.kind === 'pull' && branch.isCurrent) {
      await pullFolder(folderPath)
    } else if (action.kind === 'pull') {
      await fastForwardBranch(folderPath, branch.name)
    } else if (action.kind === 'fetch') {
      await fetchFolder(folderPath)
    }
  }

  function checkoutBranch(branch: BranchSummary) {
    void checkoutRef(
      folderPath,
      branch.kind === 'remote'
        ? { kind: 'remote', remoteName: branch.name, localName: localNameForRemoteRef(branch.name) }
        : { kind: 'branch', name: branch.name }
    )
  }
</script>

<div class="flex h-full min-h-0 flex-col overflow-hidden text-base">
  <div class="flex shrink-0 items-center gap-1.5 border-b border-edge px-2 py-1.5">
    <div class="min-w-0 flex-1">
      <SearchInput
        bind:value={search}
        placeholder="Filter branches…"
        aria-label="Filter branches"
        class="h-7 py-1 text-sm"
        spellcheck={false}
      />
    </div>

    <DropdownMenu.Root>
      <DropdownMenu.Trigger class={iconButtonVariants()} aria-label="Branch actions">
        <Icon icon={MoreHorizontalIcon} size={13} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Content class="min-w-[210px]" align="end">
        <DropdownMenu.Item onSelect={() => openCreateDialog()}>
          <Icon icon={PlusIcon} size={14} />
          <span>Create Branch…</span>
        </DropdownMenu.Item>
        <DropdownMenu.Item onSelect={() => void checkoutTo(folderPath)}>
          <Icon icon={CheckIcon} size={14} />
          <span>Checkout to…</span>
        </DropdownMenu.Item>

        <DropdownMenu.Separator />

        <DropdownMenu.Item disabled={entry?.fetching === true} onSelect={() => void runFetch()}>
          <Icon icon={RefreshCwIcon} size={14} />
          <span>Fetch</span>
        </DropdownMenu.Item>
        <DropdownMenu.Item
          disabled={!summary?.branch || !!summary?.upstream}
          onSelect={() => void publishBranch(folderPath)}
        >
          <Icon icon={CloudUploadIcon} size={14} />
          <span>Publish Branch</span>
        </DropdownMenu.Item>
        <DropdownMenu.Sub>
          <DropdownMenu.SubTrigger>
            <Icon icon={CloudIcon} size={14} />
            <span>Remotes</span>
          </DropdownMenu.SubTrigger>
          <DropdownMenu.SubContent>
            <DropdownMenu.Item onSelect={() => void addRemote(folderPath)}>
              <Icon icon={PlusIcon} size={14} />
              <span>Add Remote…</span>
            </DropdownMenu.Item>
            <DropdownMenu.Item onSelect={() => void renameRemote(folderPath)}>
              <Icon icon={PencilIcon} size={14} />
              <span>Rename Remote…</span>
            </DropdownMenu.Item>
            <DropdownMenu.Item onSelect={() => void setRemoteUrl(folderPath)}>
              <Icon icon={CloudIcon} size={14} />
              <span>Set Remote URL…</span>
            </DropdownMenu.Item>
            <DropdownMenu.Item destructive onSelect={() => void removeRemote(folderPath)}>
              <Icon icon={Delete02Icon} size={14} />
              <span>Remove Remote…</span>
            </DropdownMenu.Item>
          </DropdownMenu.SubContent>
        </DropdownMenu.Sub>

        <DropdownMenu.Separator />

        <DropdownMenu.Item disabled={summary?.unborn} onSelect={() => void deleteMergedBranches(folderPath)}>
          <Icon icon={Delete02Icon} size={14} />
          <span>Delete Merged Branches…</span>
        </DropdownMenu.Item>

        <DropdownMenu.Separator />

        <DropdownMenu.Item onSelect={toggleLayout}>
          {#if prefs?.layout === 'tree'}
            <Icon icon={ListIcon} size={14} />
            <span>Switch to Flat List</span>
          {:else}
            <Icon icon={ListTreeIcon} size={14} />
            <span>Switch to Tree</span>
          {/if}
        </DropdownMenu.Item>
        <DropdownMenu.Item onSelect={toggleSort}>
          {#if prefs?.sort === 'alpha'}
            <Icon icon={ArrowDownZeroOneIcon} size={14} />
            <span>Sort by Date</span>
          {:else}
            <Icon icon={ArrowDownAZIcon} size={14} />
            <span>Sort Alphabetically</span>
          {/if}
        </DropdownMenu.Item>
        <DropdownMenu.Item onSelect={toggleShowRemote}>
          {#if prefs?.showRemote}
            <Icon icon={CloudOffIcon} size={14} />
            <span>Hide Remote Branches</span>
          {:else}
            <Icon icon={CloudIcon} size={14} />
            <span>Show Remote Branches</span>
          {/if}
        </DropdownMenu.Item>
      </DropdownMenu.Content>
    </DropdownMenu.Root>
  </div>

  <div class="min-h-0 flex-1 overflow-y-auto" inert={entry?.preview}>
    {#if !entry || entry.error}
      <div class="px-2.5 py-2"><BranchListStatus {folderPath} /></div>
    {:else if entry.list.length === 0}
      <div class="px-2.5 py-2 text-sm text-subtle">No branches yet.</div>
    {:else}
      <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
        {#if filtered.current}
          <div class="relative py-1">
            {@render branchSectionHeader('Current')}
            {@render branchRow(filtered.current, 0)}
          </div>
        {/if}

        <div class="relative py-1">
          {@render branchSectionHeader('Local', filtered.locals.length)}
          {#if filtered.locals.length === 0}
            <div class="px-2.5 py-1 text-xs text-subtle">No matches.</div>
          {:else if prefs?.layout === 'tree' && localTree}
            {#each localTree as node (node.fullName)}
              {@render treeNode(node, 0)}
            {/each}
          {:else}
            {#each filtered.locals as branch (branch.name)}
              {@render branchRow(branch, 0)}
            {/each}
          {/if}
        </div>

        {#if prefs?.showRemote}
          <div class="relative py-1">
            {@render branchSectionHeader('Remote', filtered.remotes.length)}
            {#if filtered.remotes.length === 0}
              <div class="px-2.5 py-1 text-xs text-subtle">No remote branches.</div>
            {:else}
              {#each filtered.remotes as branch (branch.name)}
                {@render branchRow(branch, 0)}
              {/each}
            {/if}
          </div>
        {/if}
      </Tooltip.Provider>
    {/if}
  </div>
</div>

{#snippet branchTooltip(branch: BranchSummary, color: string)}
  {@const branchAge = timeAgo(branch.tip.date)}
  <div class="flex max-w-90 flex-col gap-2 py-0.5">
    <div class="flex items-center gap-1.5">
      <Icon icon={GitBranchIcon} size={10} style="color: {color}" />
      <span class="min-w-0 truncate font-mono text-sm text-fg">{branch.name}</span>
      <span class="shrink-0 rounded bg-surface px-1 py-px text-2xs text-muted uppercase">{branch.kind}</span>
    </div>

    <p class="text-sm leading-snug text-fg">{branch.tip.subject}</p>

    <div class="flex items-center gap-1 text-xs">
      <span class="font-mono text-accent">{branch.tip.shortHash}</span>
      <span class="text-muted">{branch.tip.author}</span>
      <span class="text-subtle">,</span>
      <Icon icon={Clock01Icon} size={10} class="text-subtle" />
      <span class="text-muted">{branchAge}</span>
      <span class="text-subtle">({formatFullDate(branch.tip.date)})</span>
    </div>

    {#if branch.upstream}
      <div class="flex min-w-0 items-center gap-1 text-xs">
        <span class="text-subtle">Upstream</span>
        <span class="truncate font-mono text-muted">{branch.upstream}</span>
      </div>
    {:else if branch.kind === 'local'}
      <div class="text-xs text-subtle">No upstream configured.</div>
    {/if}

    {#if branch.worktreePath}
      <div class="space-y-1 text-xs">
        <div class="flex items-center gap-1 text-muted">
          <Icon icon={ListTreeIcon} size={11} class={branch.isCurrent ? 'text-accent' : 'text-muted'} />
          <span>{branch.isCurrent ? 'Current worktree' : 'Checked out in another worktree'}</span>
        </div>
        <div class="font-mono break-all text-muted">{displayLocation(branch.worktreePath)}</div>
      </div>
    {/if}

    {#if branch.ahead > 0 || branch.behind > 0}
      <div class="flex items-center gap-1.5 text-xs">
        {#if branch.ahead > 0}
          <span class="text-success">{branch.ahead} ahead</span>
        {/if}
        {#if branch.behind > 0}
          <span class="text-warning">{branch.behind} behind</span>
        {/if}
      </div>
    {/if}
  </div>
{/snippet}

{#snippet branchHistory(branch: BranchSummary, depth: number)}
  {@const history = historyByBranch.get(branch.name)}
  {@const color = branchColor(branch)}
  <div class="bg-surface">
    {#if history?.loading && history.commits.length === 0}
      <SidebarNote {depth} class="text-subtle">Loading commits...</SidebarNote>
    {:else if history?.error}
      <SidebarNote {depth} class="text-danger">
        {history.error}
      </SidebarNote>
    {:else if !history || history.commits.length === 0}
      <SidebarNote {depth} class="text-subtle">No commits found.</SidebarNote>
    {:else}
      <GitCommitList {folderPath} commits={history.commits} {details}>
        {#snippet children(tether)}
          {#each history.commits as commit (commit.hash)}
            <GitCommitRow
              {commit}
              graphColor={color}
              showRefs={false}
              indent={treeIndentValue(depth)}
              {tether}
              onPrefetch={details.prefetch}
            />
          {/each}
        {/snippet}
      </GitCommitList>

      {#if history.loading}
        <SidebarNote {depth} class="text-subtle">Loading commits...</SidebarNote>
      {:else if !history.exhausted}
        <SidebarRow
          density="compact"
          tone="muted"
          on="surface"
          {depth}
          onclick={() => void loadBranchHistory(branch, history.limit + BRANCH_HISTORY_PAGE_SIZE)}
        >
          <Icon icon={MoreHorizontalIcon} size={12} class="shrink-0" />
          <span>Show More</span>
        </SidebarRow>
      {/if}
    {/if}
  </div>
{/snippet}

{#snippet branchSectionHeader(label: string, count: number | null = null)}
  <div class="group/hdr relative flex items-center px-2.5 py-1">
    <span class="text-xs font-medium tracking-wide text-muted uppercase">
      {label}{count !== null && count > 0 ? ` (${count})` : ''}
    </span>
  </div>
{/snippet}

{#snippet treeNode(node: BranchTreeNode, depth: number)}
  {#if node.branch}
    {@render branchRow(node.branch, depth, node.isSelf ? '(self)' : null)}
  {:else}
    <SidebarRow behavior="display" density="compact" tone="muted" {depth}>
      <span class="truncate">{node.name}/</span>
    </SidebarRow>
  {/if}
  {#each node.children as child (child.fullName)}
    {@render treeNode(child, depth + 1)}
  {/each}
{/snippet}

{#snippet branchRow(branch: BranchSummary, depth: number, displayName: string | null = null)}
  {@const action = smartAction(branch)}
  {@const branchAge = timeAgo(branch.tip.date)}
  {@const color = branchColor(branch)}
  {@const isExpanded = expandedBranch === branch.name}
  {@const hasRemoteActions = branch.kind === 'local'}
  <ContextMenu.Root>
    <ContextMenu.Trigger class="contents">
      <div
        class="{sidebarRowVariants({
          behavior: 'disclosure',
          density: 'compact',
          pressed: branch.isCurrent || isExpanded
        })} group"
        style:padding-left={treeIndent(depth)}
      >
        <Tooltip.Root>
          <Tooltip.Trigger
            type="button"
            class="flex h-full min-w-0 flex-1 items-center gap-1.5 border-none bg-transparent p-0 text-left focus-visible:shadow-focus-ring focus-visible:outline-none"
            aria-label={`${branch.name} branch`}
            aria-expanded={isExpanded}
            onclick={() => toggleBranchHistory(branch)}
          >
            <Icon icon={GitBranchIcon} size={12} class={branch.isCurrent ? 'text-accent' : 'text-muted'} {color} />
            <span class="min-w-0 flex-1 truncate">
              {displayName ??
                (prefs?.layout === 'tree' && branch.kind === 'local' ? basename(branch.name) : branch.name)}
            </span>
            {#if branch.worktreePath}
              <Icon
                icon={ListTreeIcon}
                size={11}
                class={branch.isCurrent ? 'shrink-0 text-accent' : 'shrink-0 text-muted'}
                aria-label={branch.isCurrent ? 'Current worktree' : 'Checked out elsewhere'}
              />
            {/if}

            <AheadBehindBadge ahead={branch.ahead} behind={branch.behind} />
          </Tooltip.Trigger>
          <Tooltip.Content class="max-w-90" sideOffset={6} side="right" align="center">
            {@render branchTooltip(branch, color)}
          </Tooltip.Content>
        </Tooltip.Root>

        <div class="relative h-full w-[68px] shrink-0">
          <span
            class="absolute inset-y-0 right-0 flex max-w-full items-center justify-end truncate text-2xs text-subtle group-hover:hidden touch:hidden"
          >
            {branchAge}
          </span>
          <div class="absolute inset-y-0 right-0 hidden items-center gap-0.5 group-hover:flex touch:flex">
            {#if !branch.isCurrent}
              <IconButton
                tooltip="Compare with HEAD"
                tooltipSide="left"
                onclick={(event) => {
                  event.stopPropagation()
                  compareWithHead(branch)
                }}
              >
                <Icon icon={GitCompareIcon} size={12} />
              </IconButton>
            {/if}
            {#if action.kind !== 'disabled'}
              <IconButton
                tooltip={action.label}
                tooltipSide="left"
                onclick={(event) => {
                  event.stopPropagation()
                  void runSmartAction(branch)
                }}
              >
                {#if action.kind === 'push'}
                  <Icon icon={ArrowUpFromLineIcon} size={12} />
                {:else if action.kind === 'pull'}
                  <Icon icon={ArrowDownToLineIcon} size={12} />
                {:else}
                  <Icon icon={RefreshIcon} size={12} />
                {/if}
              </IconButton>
            {/if}
            {#if !branch.isCurrent}
              <IconButton
                tooltip="Checkout"
                tooltipSide="left"
                onclick={(event) => {
                  event.stopPropagation()
                  checkoutBranch(branch)
                }}
              >
                <Icon icon={CheckIcon} size={12} />
              </IconButton>
            {/if}
          </div>
        </div>
      </div>
    </ContextMenu.Trigger>

    <ContextMenu.Content>
      {@const worktreePath = branch.worktreePath}
      {#if !branch.isCurrent}
        <ContextMenu.Item onSelect={() => checkoutBranch(branch)}>
          <Icon icon={CheckIcon} size={14} />
          <span>Checkout</span>
        </ContextMenu.Item>
      {/if}
      {#if worktreePath && !branch.isCurrent}
        <ContextMenu.Item onSelect={() => void openFolder(worktreePath)}>
          <Icon icon={FolderOpenIcon} size={14} />
          <span>Open Worktree</span>
        </ContextMenu.Item>
      {/if}
      <ContextMenu.Item
        onSelect={() => void checkoutRef(folderPath, { kind: 'detached', rev: branch.name, label: branch.name })}
      >
        <Icon icon={GitBranchIcon} size={14} />
        <span>Checkout (Detached)</span>
      </ContextMenu.Item>

      {#if !branch.isCurrent}
        <ContextMenu.Separator />
        <ContextMenu.Item onSelect={() => openMergeDialog(branch)}>
          <Icon icon={GitMergeIcon} size={14} />
          <span>Merge into Current…</span>
        </ContextMenu.Item>
        <ContextMenu.Item onSelect={() => void rebaseCurrentOnto(folderPath, branch.name)}>
          <Icon icon={GitPullRequestIcon} size={14} />
          <span>Rebase Current onto This…</span>
        </ContextMenu.Item>
      {/if}

      <ContextMenu.Separator />

      <ContextMenu.Item onSelect={() => openCreateDialog(branch.name)}>
        <Icon icon={PlusIcon} size={14} />
        <span>Create Branch…</span>
      </ContextMenu.Item>
      <ContextMenu.Item onSelect={() => void createTag(folderPath, branch.name, branch.name)}>
        <Icon icon={Tag01Icon} size={14} />
        <span>Create Tag…</span>
      </ContextMenu.Item>
      <ContextMenu.Item onSelect={() => openCreateWorktreeDialog(branch)}>
        <Icon icon={ListTreeIcon} size={14} />
        <span>Create Worktree…</span>
      </ContextMenu.Item>
      {#if branch.kind === 'local'}
        <ContextMenu.Item onSelect={() => openRenameDialog(branch)}>
          <Icon icon={PencilIcon} size={14} />
          <span>Rename…</span>
        </ContextMenu.Item>
      {/if}
      {#if !branch.isCurrent}
        <ContextMenu.Item destructive onSelect={() => openDeleteDialog(branch)}>
          <Icon icon={Delete02Icon} size={14} />
          <span>Delete…</span>
        </ContextMenu.Item>

        <ContextMenu.Separator />

        <ContextMenu.Item onSelect={() => compareWithHead(branch)}>
          <Icon icon={GitCompareIcon} size={14} />
          <span>Compare with HEAD</span>
        </ContextMenu.Item>
      {/if}

      {#if hasRemoteActions}
        <ContextMenu.Separator />

        {#if branch.kind === 'local' && branch.isCurrent && branch.upstream}
          <ContextMenu.Item onSelect={() => void pullFolder(folderPath, false)}>
            <Icon icon={ArrowDownToLineIcon} size={14} />
            <span>Pull</span>
          </ContextMenu.Item>
          <ContextMenu.Item onSelect={() => void pullFolder(folderPath, true)}>
            <Icon icon={ArrowDownToLineIcon} size={14} />
            <span>Pull (Rebase)</span>
          </ContextMenu.Item>
        {/if}
        {#if branch.kind === 'local' && branch.upstream}
          <ContextMenu.Item onSelect={() => void pushFolder(folderPath, branch.name)}>
            <Icon icon={ArrowUpFromLineIcon} size={14} />
            <span>Push</span>
          </ContextMenu.Item>
        {/if}
        {#if branch.kind === 'local' && !branch.upstream}
          <ContextMenu.Item onSelect={() => void publishBranch(folderPath, branch.name)}>
            <Icon icon={CloudUploadIcon} size={14} />
            <span>Publish Branch</span>
          </ContextMenu.Item>
        {/if}
        {#if branch.kind === 'local' && !branch.isCurrent && branch.behind > 0 && branch.upstream}
          <ContextMenu.Item onSelect={() => void fastForwardBranch(folderPath, branch.name)}>
            <Icon icon={ArrowDownToLineIcon} size={14} />
            <span>Fast-Forward</span>
          </ContextMenu.Item>
        {/if}
        {#if branch.kind === 'local'}
          <ContextMenu.Item onSelect={() => openUpstreamDialog(branch)}>
            <Icon icon={CloudIcon} size={14} />
            <span>Set Upstream…</span>
          </ContextMenu.Item>
        {/if}
        {#if branch.kind === 'local' && branch.upstream}
          <ContextMenu.Item onSelect={() => void unsetUpstream(folderPath, branch.name)}>
            <Icon icon={CloudOffIcon} size={14} />
            <span>Unset Upstream</span>
          </ContextMenu.Item>
        {/if}
      {/if}

      <ContextMenu.Separator />

      <ContextMenu.Item onSelect={() => void copyToClipboard(branch.name, 'Copy branch name failed')}>
        <Icon icon={ClipboardIcon} size={14} />
        <span>Copy Branch Name</span>
      </ContextMenu.Item>
      <ContextMenu.Item onSelect={() => void copyToClipboard(branch.tip.hash, 'Copy commit hash failed')}>
        <Icon icon={ClipboardIcon} size={14} />
        <span>Copy Commit Hash</span>
      </ContextMenu.Item>
    </ContextMenu.Content>
  </ContextMenu.Root>

  {#if isExpanded}
    {@render branchHistory(branch, depth)}
  {/if}
{/snippet}
