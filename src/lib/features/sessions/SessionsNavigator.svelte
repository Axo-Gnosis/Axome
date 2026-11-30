<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { SearchInput } from '$lib/components/ui/input'
  import { Kbd } from '$lib/components/ui/kbd'
  import { SidebarNote, SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import { getActiveWork } from '$lib/features/active-work/state.svelte'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { chatHostKey } from '$lib/features/chat/identity'
  import { getSavedProjects, projectName, removeSavedProject } from '$lib/features/projects/state.svelte'
  import { startShell } from '$lib/features/shells/service.svelte'
  import { closeOpenItem, newChat, openSessionItem } from '$lib/features/workbench/actions.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { getOpenItems } from '$lib/features/workbench/openItems.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { IndexedSession } from '$lib/types/backend'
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
    buildSessionItems,
    formatRowTime,
    formatSessionTimestamp,
    type SessionItem
  } from './items'
  import type { OpenItem } from './openItem'
  import { matchesSessionItem, parseSessionQuery, sortSessionItems, type SessionSort } from './query'
  import SessionFilterMenu from './SessionFilterMenu.svelte'
  import SessionRow from './SessionRow.svelte'
  import { activateSessionsFolder, getSessionIndex } from './state.svelte'

  const SEARCH_PAGE = 100
  const DEFAULT_PROJECT_ROWS = 5
  const PROJECT_ROWS_STEP = 10
  const KBD_HINT_CLASS = 'h-4 min-w-4 px-1 text-2xs'

  let { onContextMenuOpen }: { onContextMenuOpen: () => void } = $props()

  let savedProjects = $derived(getSavedProjects())
  let activeWork = $derived(getActiveWork())
  let activeFolderPath = $derived(getActiveFolderPath())
  let openItems = $derived(getOpenItems())

  let query = $state('')
  let sort = $state<SessionSort>('updated:desc')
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

  $effect(() => {
    const active = activeFolderPath
    if (active) {
      const normalized = normalizeAbsolutePath(active)
      const match = savedProjects.find((p) => normalizeAbsolutePath(p.path) === normalized)
      if (match && expandedProjects[match.path] === undefined) {
        expandedProjects = { ...expandedProjects, [match.path]: true }
      }
    }
  })

  $effect(() => {
    const wanted = new Set(openItems.map(({ folderPath }) => normalizeAbsolutePath(folderPath)))
    for (const { path } of savedProjects) {
      if (expandedProjects[path]) wanted.add(normalizeAbsolutePath(path))
    }
    untrack(() => {
      for (const folder of wanted) {
        if (!sessionIndexReleases.has(folder)) {
          sessionIndexReleases.set(folder, activateSessionsFolder(folder))
        }
      }
      for (const [folder, release] of sessionIndexReleases) {
        if (!wanted.has(folder)) {
          release()
          sessionIndexReleases.delete(folder)
        }
      }
    })
  })

  // Effect reruns reconcile only the delta; unchanged folders keep their indexes and pending reads.
  onDestroy(() => {
    for (const release of sessionIndexReleases.values()) release()
    sessionIndexReleases.clear()
  })

  // Build unified SessionItems per folder across all saved projects + active work.
  let itemsByFolder = $derived.by(() => {
    const folders = new Map<string, string>()
    for (const { path } of savedProjects) {
      folders.set(normalizeAbsolutePath(path), path)
    }
    for (const chat of activeWork.chats) {
      const norm = normalizeAbsolutePath(chat.folderPath)
      if (!folders.has(norm)) folders.set(norm, chat.folderPath)
    }
    for (const term of activeWork.terminals) {
      const norm = normalizeAbsolutePath(term.folderPath)
      if (!folders.has(norm)) folders.set(norm, term.folderPath)
    }

    const map = new Map<string, SessionItem[]>()
    for (const [norm, folderPath] of folders) {
      map.set(
        norm,
        buildSessionItems({
          folderPath,
          activeChats: activeWork.chats,
          activeTerminals: activeWork.terminals,
          openItems,
          indexed: getSessionIndex(folderPath).snapshot?.sessions ?? []
        })
      )
    }
    return map
  })

  let allItems = $derived([...itemsByFolder.values()].flat())
  let indexedByHostKey = $derived.by(() => {
    const map = new Map<string, IndexedSession>()
    for (const { target, indexed } of allItems) {
      if (indexed) map.set(chatHostKey(target.folderPath, indexed.sessionId), indexed)
    }
    return map
  })

  let openEntries = $derived.by((): { openItem: OpenItem; item: SessionItem }[] => {
    return openItems.map((openItem) => ({
      openItem,
      item: buildOpenSessionItem(openItem, { chatsByHostKey: activeWork.chatsByHostKey, indexedByHostKey })
    }))
  })

  onMount(() => {
    const timer = setInterval(() => (nowMs = Date.now()), 60_000)
    return () => clearInterval(timer)
  })

  let parsed = $derived(parseSessionQuery(query))
  let filtering = $derived(query.trim().length > 0)
  let flatMode = $derived(filtering || sort !== 'updated:desc')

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

  function toggleProjectExpand(path: string) {
    expandedProjects = { ...expandedProjects, [path]: !expandedProjects[path] }
  }

  function projectRecentItems(folderPath: string): SessionItem[] {
    const items = itemsByFolder.get(normalizeAbsolutePath(folderPath))
    return sortSessionItems(
      items?.filter((item) => item.target.kind === 'chat' && !item.isArchived && item.target.key === undefined) ?? [],
      'updated:desc'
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
      {#if matches.length === 0}
        <SidebarNote>No matching sessions</SidebarNote>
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
            {@const isFocused =
              activeFolderPath !== null &&
              normalizeAbsolutePath(activeFolderPath) === normalizeAbsolutePath(folderPath)}
            {@const isExpanded = !!expandedProjects[folderPath]}
            {@const isRemote = splitRemotePath(folderPath) !== null}
            {@const recent = isExpanded ? projectRecentItems(folderPath) : []}
            {@const limit = projectVisibleLimits[folderPath] ?? DEFAULT_PROJECT_ROWS}
            {@const visibleRecent = recent.slice(0, limit)}
            {@const hiddenCount = Math.max(0, recent.length - visibleRecent.length)}

            {#snippet projectChildren()}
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
                    onclick={() => toggleProjectExpand(folderPath)}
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
