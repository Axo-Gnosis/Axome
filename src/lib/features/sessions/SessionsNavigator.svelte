<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte'
  import { getHostConnection } from '$lib/api/hostConnection.svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { SearchInput } from '$lib/components/ui/input'
  import { Kbd } from '$lib/components/ui/kbd'
  import { SidebarNote, SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import { getActiveChat } from '$lib/features/active-work/state.svelte'
  import { getRemoteStatus, watchRemoteStatuses } from '$lib/features/remotes/status.svelte'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { getSavedProjects, projectName, removeSavedProject } from '$lib/features/projects/state.svelte'
  import { startShell } from '$lib/features/shells/service.svelte'
  import { closeOpenItem, newChat, openSessionItem } from '$lib/features/workbench/actions.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { getOpenItems } from '$lib/features/workbench/openItems.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { normalizeAbsolutePath, splitRemotePath } from '$lib/utils/paths'
  import {
    Add01Icon,
    Delete02Icon,
    MessagesSquareIcon,
    MoreHorizontalIcon,
    PlusIcon,
    ServerIcon,
    TerminalIcon
  } from '@hugeicons/core-free-icons'
  import {
    buildOpenSessionItem,
    createSessionItemProjection,
    EMPTY_INDEX,
    findIndexedSession,
    formatRowTime,
    formatSessionTimestamp,
    type SessionItem
  } from './items'
  import type { OpenItem } from './openItem'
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
  import SessionFilterMenu from './SessionFilterMenu.svelte'
  import SessionRow from './SessionRow.svelte'
  import { activateSessionsFolder, getSessionIndex } from './state.svelte'
  import { getSessionWorkByFolder } from './work.svelte'

  const SEARCH_PAGE = 100
  const DEFAULT_PROJECT_ROWS = 5
  const PROJECT_ROWS_STEP = 10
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

  // Expanded project keys and paginated visible row counts per project.
  let expandedProjects = $state<Record<string, boolean>>({})
  let projectVisibleLimits = $state<Record<string, number>>({})

  const sessionIndexReleases = new Map<string, () => void>()
  const projection = createSessionItemProjection()

  let filtering = $derived(query.trim().length > 0)
  let flatMode = $derived(isFlatSessionView(query, sort))
  let history = $derived(
    sessionHistoryFolders({
      projects: projectPaths,
      liveFolders: workByFolder.liveFolders,
      openFolders: workByFolder.openFolders,
      expanded: (folder) => expandedProjects[folder] === true,
      flat: flatMode
    })
  )

  $effect(() => {
    if (!activeFolderPath) return
    const folder = normalizeAbsolutePath(activeFolderPath)
    if (projectPaths.some((path) => normalizeAbsolutePath(path) === folder)) {
      untrack(() => {
        if (expandedProjects[folder] === undefined) expandedProjects[folder] = true
      })
    }
  })

  $effect(() => {
    const { observed, searchable } = history
    const projected = flatMode || filterMenuOpen ? new Set([...observed, ...searchable]) : observed
    untrack(() => {
      for (const folder of observed) {
        if (!sessionIndexReleases.has(folder)) sessionIndexReleases.set(folder, activateSessionsFolder(folder))
      }
      for (const [folder, release] of sessionIndexReleases) {
        if (observed.has(folder)) continue
        release()
        sessionIndexReleases.delete(folder)
      }
      projection.retain(projected)
    })
  })

  onDestroy(() => {
    for (const release of sessionIndexReleases.values()) release()
  })

  function folderItems(folder: string): SessionItem[] {
    const indexed = getSessionIndex(folder).snapshot?.sessions ?? EMPTY_INDEX
    return projection.get(folder, workByFolder.forFolder(folder), indexed)
  }

  let allItems = $derived(flatMode || filterMenuOpen ? [...history.searchable].flatMap(folderItems) : [])

  let openEntries = $derived.by((): { openItem: OpenItem; item: SessionItem }[] => {
    if (flatMode) return []
    return getOpenItems().map((openItem) => {
      const { folderPath } = openItem
      const id = openItem.kind === 'chat' ? openItem.sessionId : null
      const item =
        id === null
          ? buildOpenSessionItem(openItem)
          : buildOpenSessionItem(
              openItem,
              getActiveChat(folderPath, id),
              findIndexedSession(getSessionIndex(folderPath).snapshot?.sessions ?? EMPTY_INDEX, id)
            )
      return { openItem, item }
    })
  })

  onMount(watchRemoteStatuses)
  onMount(() => {
    const timer = setInterval(() => (nowMs = Date.now()), 60_000)
    return () => clearInterval(timer)
  })

  let parsed = $derived(parseSessionQuery(query))

  function folderHistoryAvailability(folder: string) {
    const connection = getHostConnection()
    const remote = splitRemotePath(folder)
    const connected =
      (connection === null || connection === 'connected') &&
      (!remote || getRemoteStatus(remote.server)?.connected !== false)
    return sessionHistoryAvailability(getSessionIndex(folder), connected)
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
      if (item) void openSessionItem(item.target)
    }
  }

  export async function revealProject(path: string): Promise<void> {
    const folder = normalizeAbsolutePath(path)
    query = ''
    sort = DEFAULT_SESSION_SORT
    resetSearchPosition()
    filterMenuOpen = false
    expandedProjects[folder] = true
    await tick()
    const trigger = listEl?.querySelector<HTMLElement>(`[data-session-project="${CSS.escape(folder)}"]`)
    trigger?.focus({ preventScroll: true })
    trigger?.scrollIntoView({ block: 'nearest' })
  }

  function projectRecentItems(folder: string): SessionItem[] {
    return sortSessionItems(
      folderItems(folder).filter(
        (item) => item.target.kind === 'chat' && !item.isArchived && item.target.key === undefined
      ),
      DEFAULT_SESSION_SORT
    )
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
      <!-- OPEN section -->
      {#if openEntries.length > 0}
        <SidebarDivision title="Open" on="surface" border={false}>
          {#snippet titleExtra()}
            <span class="font-mono text-xs text-subtle tabular-nums">{openEntries.length}</span>
          {/snippet}
          {#each openEntries as entry (entry.openItem.key)}
            <SessionRow
              item={entry.item}
              variant="active"
              inOpenList
              on="surface"
              projectLabel={projectName(entry.openItem.folderPath)}
              onClose={() => void closeOpenItem(entry.openItem)}
              onContextMenuOpenChange={trackContextMenu}
              {nowMs}
            />
          {/each}
        </SidebarDivision>
      {/if}

      <!-- PROJECTS section -->
      <SidebarDivision title="Projects" on="surface" border={openEntries.length > 0}>
        {#snippet headerActions()}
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
            {@const isFocused = activeFolderPath !== null && normalizeAbsolutePath(activeFolderPath) === folder}
            {@const isExpanded = !!expandedProjects[folder]}
            {@const isRemote = splitRemotePath(folderPath) !== null}
            {@const availability = isExpanded ? folderHistoryAvailability(folder) : null}
            {@const recent = isExpanded ? projectRecentItems(folder) : []}
            {@const limit = projectVisibleLimits[folderPath] ?? DEFAULT_PROJECT_ROWS}
            {@const visibleRecent = recent.slice(0, limit)}
            {@const hiddenCount = Math.max(0, recent.length - visibleRecent.length)}

            {#snippet projectChildren()}
              {#if availability && availability !== 'ready'}
                <div role="status">
                  <SidebarNote>
                    {availability === 'pending' ? 'Loading session history…' : 'Session history is unavailable'}
                  </SidebarNote>
                </div>
              {/if}
              {#if visibleRecent.length === 0}
                <SidebarRow
                  density="compact"
                  tone="muted"
                  on="surface"
                  divider={false}
                  onclick={() => void newChat(folderPath)}
                >
                  <Icon icon={PlusIcon} size={12} class="shrink-0" />
                  <span>New chat</span>
                </SidebarRow>
              {:else}
                {#each visibleRecent as item (item.key)}
                  <SessionRow
                    {item}
                    variant="compact"
                    on="surface"
                    timeLabel={formatRowTime(item.updatedAt, nowMs)}
                    onContextMenuOpenChange={trackContextMenu}
                    {nowMs}
                  />
                {/each}
                {#if hiddenCount > 0}
                  <SidebarRow
                    density="compact"
                    tone="muted"
                    on="surface"
                    divider={false}
                    onclick={() =>
                      (projectVisibleLimits = {
                        ...projectVisibleLimits,
                        [folderPath]: limit + PROJECT_ROWS_STEP
                      })}
                  >
                    <Icon icon={MoreHorizontalIcon} size={12} class="shrink-0" />
                    <span class="font-mono text-xs">Show more ({hiddenCount} older)</span>
                  </SidebarRow>
                {/if}
              {/if}
            {/snippet}

            <div class={cn(index > 0 && 'border-t border-edge')}>
              <ContextMenu.Root onOpenChange={trackContextMenu}>
                <ContextMenu.Trigger class="contents">
                  <SidebarRow
                    behavior="disclosure"
                    density="normal"
                    on="surface"
                    divider={false}
                    pressed={isFocused}
                    expanded={isExpanded}
                    content={projectChildren}
                    data-session-project={folder}
                    onclick={() => (expandedProjects[folder] = !isExpanded)}
                  >
                    {#if isRemote}
                      <Icon icon={ServerIcon} size={12} class="shrink-0 text-muted" />
                    {/if}
                    <span class={cn('min-w-0 flex-1 truncate font-medium', isFocused ? 'text-bright' : 'text-fg')}>
                      {projectName(folderPath)}
                    </span>
                    <DisclosureChevron open={isExpanded} size={12} class="text-muted" />
                  </SidebarRow>
                </ContextMenu.Trigger>
                <ContextMenu.Content>
                  <ContextMenu.Item onSelect={() => void newChat(folderPath)}>
                    <Icon icon={MessagesSquareIcon} size={14} />
                    <span>New Chat</span>
                  </ContextMenu.Item>
                  <ContextMenu.Item onSelect={() => void startShell(folderPath)}>
                    <Icon icon={TerminalIcon} size={14} />
                    <span>New Terminal</span>
                  </ContextMenu.Item>
                  <ContextMenu.Separator />
                  <ContextMenu.Item destructive onSelect={() => void removeSavedProject(folderPath)}>
                    <Icon icon={Delete02Icon} size={14} />
                    <span>Remove Project</span>
                  </ContextMenu.Item>
                </ContextMenu.Content>
              </ContextMenu.Root>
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
