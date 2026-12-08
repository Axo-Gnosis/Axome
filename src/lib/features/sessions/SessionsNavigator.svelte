<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { SearchInput } from '$lib/components/ui/input'
  import { Kbd } from '$lib/components/ui/kbd'
  import { SidebarNote, SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import { watchRemoteStatuses } from '$lib/features/remotes/status.svelte'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { getSavedProjects, projectName } from '$lib/features/projects/state.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { normalizeAbsolutePath } from '$lib/utils/paths'
  import { Add01Icon, ChevronsDownUpIcon, UnfoldMoreIcon } from '@hugeicons/core-free-icons'
  import { createSessionItemProjection, EMPTY_INDEX, formatSessionTimestamp, type SessionItem } from './items'
  import {
    DEFAULT_SESSION_SORT,
    isFlatSessionView,
    matchesSessionItem,
    parseSessionQuery,
    sessionHistoryAvailability,
    sessionHistoryFolders,
    sortSessionItems,
    type SessionSort
  } from './query'
  import ProjectNavigatorRow from './ProjectNavigatorRow.svelte'
  import SessionFilterMenu from './SessionFilterMenu.svelte'
  import SessionRow from './SessionRow.svelte'
  import { activateSessionsFolder, getSessionIndex, observeSessionsCache } from './state.svelte'
  import { getSessionWorkByFolder, isProjectHostConnected, openSessionTarget } from './work.svelte'

  const SEARCH_PAGE = 100
  const DEFAULT_PROJECT_ROWS = 4
  const PROJECT_ROWS_STEP = 5
  const KBD_HINT_CLASS = 'h-4 min-w-4 px-1 text-2xs'

  let { onContextMenuOpen }: { onContextMenuOpen: () => void } = $props()

  let savedProjects = $derived(getSavedProjects())
  let projectPaths = $derived(savedProjects.map(({ path }) => path))
  let activeFolderPath = $derived(getActiveFolderPath())
  let workByFolder = $derived(getSessionWorkByFolder())

  let query = $state('')
  let sort = $state<SessionSort>(DEFAULT_SESSION_SORT)
  let searchLimit = $state(SEARCH_PAGE)
  let searchInput = $state<HTMLInputElement | null>(null)
  let searchFocused = $state(false)
  let focusedIndex = $state(0)
  let listEl = $state<HTMLDivElement | null>(null)
  let nowMs = $state(Date.now())
  let filterMenuOpen = $state(false)
  let contextMenuCount = $state(0)

  export function isHoldingDrawerOpen(): boolean {
    return searchFocused || filterMenuOpen || contextMenuCount > 0
  }

  function trackContextMenu(open: boolean) {
    contextMenuCount = Math.max(0, contextMenuCount + (open ? 1 : -1))
    if (open) onContextMenuOpen()
  }

  // Collapsed project keys (projects start expanded) and paginated visible row counts per project.
  let collapsedProjects = $state<Record<string, boolean>>({})
  let projectVisibleLimits = $state<Record<string, number>>({})

  const sessionIndexReleases = new Map<string, () => void>()
  const sessionCacheReleases = new Map<string, () => void>()
  const projection = createSessionItemProjection()

  let filtering = $derived(query.trim().length > 0)
  let flatMode = $derived(isFlatSessionView(query, sort))
  let anyProjectExpanded = $derived(projectPaths.some((path) => !collapsedProjects[normalizeAbsolutePath(path)]))
  let history = $derived(
    sessionHistoryFolders({
      projects: projectPaths,
      liveFolders: workByFolder.liveFolders,
      openFolders: workByFolder.openFolders,
      expanded: (folder) => !collapsedProjects[folder],
      flat: flatMode
    })
  )

  function syncReleases(
    releases: Map<string, () => void>,
    wanted: ReadonlySet<string>,
    acquire: (folder: string) => () => void
  ) {
    for (const folder of wanted) if (!releases.has(folder)) releases.set(folder, acquire(folder))
    for (const [folder, release] of releases) {
      if (wanted.has(folder)) continue
      release()
      releases.delete(folder)
    }
  }

  $effect(() => {
    const { observed, searchable } = history
    // Read SQLite cache for every connected project so Pinned stays complete even when projects are collapsed.
    const cached = new Set<string>()
    for (const folder of searchable) {
      if (isProjectHostConnected(folder)) cached.add(folder)
    }
    const projected = new Set([...observed, ...searchable])
    untrack(() => {
      syncReleases(sessionCacheReleases, cached, observeSessionsCache)
      syncReleases(sessionIndexReleases, observed, activateSessionsFolder)
      projection.retain(projected)
    })
  })

  onDestroy(() => {
    for (const release of sessionIndexReleases.values()) release()
    for (const release of sessionCacheReleases.values()) release()
  })

  function folderItems(folder: string): SessionItem[] {
    const indexed = getSessionIndex(folder).snapshot?.sessions ?? EMPTY_INDEX
    return projection.get(folder, workByFolder.forFolder(folder), indexed)
  }

  let allItems = $derived(flatMode || filterMenuOpen ? [...history.searchable].flatMap(folderItems) : [])

  let pinnedItems = $derived.by((): SessionItem[] => {
    if (flatMode) return []
    const items: SessionItem[] = []
    for (const folder of history.searchable) {
      for (const item of folderItems(folder)) {
        if (item.isPinned) items.push(item)
      }
    }
    return items.sort((a, b) => b.updatedMs - a.updatedMs || a.key.localeCompare(b.key))
  })

  onMount(watchRemoteStatuses)
  onMount(() => {
    const timer = setInterval(() => (nowMs = Date.now()), 60_000)
    return () => clearInterval(timer)
  })

  let parsed = $derived(parseSessionQuery(query))

  function folderHistoryAvailability(folder: string) {
    return sessionHistoryAvailability(getSessionIndex(folder), isProjectHostConnected(folder))
  }

  let coverage = $derived.by(() => {
    let pending = false
    let unavailable = false
    if (flatMode) {
      for (const folder of history.searchable) {
        const availability = folderHistoryAvailability(folder)
        pending ||= availability === 'pending'
        unavailable ||= availability === 'unavailable'
      }
    }
    return { pending, unavailable }
  })

  let matches = $derived(
    flatMode
      ? sortSessionItems(
          allItems.filter((item) => matchesSessionItem(item, parsed, nowMs)),
          sort
        )
      : []
  )

  let visibleMatches = $derived(matches.slice(0, searchLimit))
  let activeIndex = $derived(visibleMatches.length > 0 ? Math.min(focusedIndex, visibleMatches.length - 1) : 0)

  function resetSearchPosition() {
    searchLimit = SEARCH_PAGE
    focusedIndex = 0
  }

  function setQuery(next: string) {
    query = next
    resetSearchPosition()
  }

  function setSort(next: SessionSort) {
    sort = next
    resetSearchPosition()
  }

  async function scrollFocusedRowIntoView(index: number) {
    await tick()
    listEl?.querySelector<HTMLElement>(`[data-session-row-idx="${index}"]`)?.scrollIntoView({ block: 'nearest' })
  }

  function searchKeydown(event: KeyboardEvent) {
    const key = logicalKey(event)
    if (key === 'Escape') {
      if (query) {
        event.preventDefault()
        setQuery('')
      } else {
        searchInput?.blur()
      }
      return
    }
    if (!flatMode || visibleMatches.length === 0) return
    if (key === 'ArrowDown') {
      event.preventDefault()
      focusedIndex = (activeIndex + 1) % visibleMatches.length
      void scrollFocusedRowIntoView(focusedIndex)
    } else if (key === 'ArrowUp') {
      event.preventDefault()
      focusedIndex = (activeIndex - 1 + visibleMatches.length) % visibleMatches.length
      void scrollFocusedRowIntoView(focusedIndex)
    } else if (key === 'Enter') {
      event.preventDefault()
      const item = visibleMatches[activeIndex]
      if (item) openSessionTarget(item.target)
    }
  }

  function setProjectCollapsed(folder: string, collapsed: boolean) {
    // Reset pagination on reopen so the collapse slide finishes without snapping mid-animation.
    if (!collapsed && collapsedProjects[folder]) delete projectVisibleLimits[folder]
    collapsedProjects[folder] = collapsed
  }

  function toggleAllProjects() {
    const collapse = anyProjectExpanded
    for (const path of projectPaths) setProjectCollapsed(normalizeAbsolutePath(path), collapse)
  }

  export async function revealProject(path: string): Promise<void> {
    const folder = normalizeAbsolutePath(path)
    query = ''
    sort = DEFAULT_SESSION_SORT
    resetSearchPosition()
    filterMenuOpen = false
    setProjectCollapsed(folder, false)
    await tick()
    const trigger = listEl?.querySelector<HTMLElement>(`[data-session-project="${CSS.escape(folder)}"]`)
    trigger?.focus({ preventScroll: true })
    trigger?.scrollIntoView({ block: 'nearest' })
  }
</script>

<!-- Search & filter bar -->
<div class="shrink-0 border-b border-edge px-2 py-1.5">
  <SearchInput
    bind:value={() => query, setQuery}
    bind:ref={searchInput}
    placeholder="is:active kind:chat project:..."
    aria-label="Search sessions"
    class="h-7 py-1 pr-7 text-sm"
    spellcheck={false}
    onfocus={() => (searchFocused = true)}
    onblur={() => (searchFocused = false)}
    onkeydown={searchKeydown}
  >
    <SessionFilterMenu
      bind:open={filterMenuOpen}
      {query}
      {parsed}
      {sort}
      active={flatMode}
      items={allItems}
      projects={savedProjects}
      onQueryChange={setQuery}
      onSortChange={setSort}
    />
  </SearchInput>
</div>

<!-- Scrollable body -->
<div bind:this={listEl} class="min-h-0 flex-1 overflow-y-auto pb-2">
  <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
    {#if flatMode}
      {#if coverage.pending || coverage.unavailable}
        <div role="status">
          {#if coverage.pending}<SidebarNote>Loading session history…</SidebarNote>{/if}
          {#if coverage.unavailable}<SidebarNote>Some session history is unavailable</SidebarNote>{/if}
        </div>
      {/if}
      {#if matches.length === 0}
        {#if !coverage.pending && !coverage.unavailable}<SidebarNote>No matching sessions</SidebarNote>{/if}
      {:else}
        <SidebarDivision title={filtering ? 'Results' : 'Sessions'} on="surface" border={false}>
          {#snippet titleExtra()}
            <span class="font-mono text-xs text-subtle tabular-nums">{matches.length}</span>
          {/snippet}
          {#each visibleMatches as item, idx (item.key)}
            <SessionRow
              {item}
              variant="search"
              on="surface"
              projectLabel={projectName(item.target.folderPath)}
              timeLabel={formatSessionTimestamp(item.updatedAt, nowMs)}
              needles={parsed.texts}
              kbdFocused={searchFocused && idx === activeIndex}
              rowIndex={idx}
              onContextMenuOpenChange={trackContextMenu}
              {nowMs}
            />
          {/each}
          {#if matches.length > visibleMatches.length}
            <SidebarRow
              density="compact"
              tone="muted"
              on="surface"
              divider={false}
              onclick={() => (searchLimit += SEARCH_PAGE)}
            >
              Show more ({matches.length - visibleMatches.length} remaining)
            </SidebarRow>
          {/if}
        </SidebarDivision>
      {/if}
    {:else}
      <!-- PINNED section -->
      {#if pinnedItems.length > 0}
        <SidebarDivision title="Pinned" on="surface" border={false}>
          {#snippet titleExtra()}
            <span class="font-mono text-xs text-subtle tabular-nums">{pinnedItems.length}</span>
          {/snippet}
          {#each pinnedItems as item (item.key)}
            {@const connected = isProjectHostConnected(item.target.folderPath)}
            <SessionRow
              {item}
              variant="active"
              showIdleStatus
              offline={!connected}
              on="surface"
              projectLabel={projectName(item.target.folderPath)}
              trailing="unpin"
              onContextMenuOpenChange={trackContextMenu}
              {nowMs}
            />
          {/each}
        </SidebarDivision>
      {/if}

      <!-- PROJECTS section -->
      <SidebarDivision title="Projects" on="surface" border={pinnedItems.length > 0}>
        {#snippet headerActions()}
          {#if savedProjects.length > 0}
            <IconButton
              tooltip={anyProjectExpanded ? 'Collapse all projects' : 'Expand all projects'}
              onclick={toggleAllProjects}
            >
              <Icon icon={anyProjectExpanded ? ChevronsDownUpIcon : UnfoldMoreIcon} size={13} />
            </IconButton>
          {/if}
          <IconButton tooltip="Open Folder…" onclick={() => openBrowser()}>
            <Icon icon={Add01Icon} size={13} />
          </IconButton>
        {/snippet}

        {#if savedProjects.length === 0}
          <div class="flex flex-col gap-2 px-2.5 py-2.5">
            <p class="text-xs leading-relaxed text-muted">
              No projects yet. Folders you open show up here with their chats and terminals.
            </p>
            <Button variant="default" size="sm" class="w-full" onclick={() => openBrowser()}>Open Folder…</Button>
          </div>
        {:else}
          {#each savedProjects as { path: folderPath }, index (folderPath)}
            {@const folder = normalizeAbsolutePath(folderPath)}
            {@const limit = projectVisibleLimits[folder] ?? DEFAULT_PROJECT_ROWS}
            <div class={cn(index > 0 && 'border-t border-edge')}>
              <ProjectNavigatorRow
                {folder}
                focused={activeFolderPath !== null && normalizeAbsolutePath(activeFolderPath) === folder}
                expanded={!collapsedProjects[folder]}
                visibleLimit={limit}
                {nowMs}
                getItems={folderItems}
                onToggle={() => setProjectCollapsed(folder, !collapsedProjects[folder])}
                onShowOlder={() => (projectVisibleLimits[folder] = limit + PROJECT_ROWS_STEP)}
                onContextMenuOpenChange={trackContextMenu}
              />
            </div>
          {/each}
        {/if}
      </SidebarDivision>
    {/if}
  </Tooltip.Provider>
</div>

{#if flatMode}
  <div class="flex h-7 shrink-0 items-center gap-2 border-t border-edge px-2.5 text-2xs text-subtle">
    <span class="inline-flex items-center gap-1">
      <Kbd class={KBD_HINT_CLASS}>↑</Kbd>
      <Kbd class={KBD_HINT_CLASS}>↓</Kbd>
      <span>move</span>
    </span>
    <span class="inline-flex items-center gap-1">
      <Kbd class={KBD_HINT_CLASS}>↵</Kbd>
      <span>open</span>
    </span>
    {#if query}
      <span class="ms-auto inline-flex items-center gap-1">
        <Kbd class={KBD_HINT_CLASS}>Esc</Kbd>
        <span>clear</span>
      </span>
    {/if}
  </div>
{/if}
