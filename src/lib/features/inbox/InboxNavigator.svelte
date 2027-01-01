<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import { SearchInput } from '$lib/components/ui/input'
  import { SidebarNote, SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import { getActiveChats, getActiveTerminals, getAllFinishedTerminals } from '$lib/features/active-work/state.svelte'
  import {
    chatsHomeLabel,
    getMachines,
    isMachineConnected,
    isSpaceFolder,
    machineName
  } from '$lib/features/machines/state.svelte'
  import {
    ensureProjectBrief,
    getProjectBranch,
    getProjectListVersion,
    getProjectRows,
    isProjectCollapsed,
    refreshProjectBriefs
  } from '$lib/features/projects/state.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { isChatSelected } from '$lib/features/workbench/openItems.svelte'
  import { getEffectivePaneLayout, getOpenTabFolders } from '$lib/features/workbench/rightPane.svelte'
  import { openChat, openFolder } from '$lib/features/workbench/state.svelte'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import InboxFilterMenu from './InboxFilterMenu.svelte'
  import InboxRow from './InboxRow.svelte'
  import ProjectGroupRow from './ProjectGroupRow.svelte'
  import { buildInboxItems, DEFAULT_INBOX_SORT, sortInboxItems, type InboxItem, type InboxSort } from './items'
  import { buildProjectGroups, PROJECT_SECTIONS, type ProjectGroup } from './projectGroups'
  import { formatProjectDoneQuery, matchesInboxItem, matchesProjectGroup, parseInboxQuery } from './query'
  import { folderLabel, getChatListVersion, getChatRows, isHostListed } from './state.svelte'

  const SEARCH_PAGE = 100

  let nowMs = $state(Date.now())
  onMount(() => {
    const timer = setInterval(() => (nowMs = Date.now()), 60_000)
    const onFocus = () => refreshProjectBriefs(watchedBriefFolders)
    window.addEventListener('focus', onFocus)
    return () => {
      clearInterval(timer)
      window.removeEventListener('focus', onFocus)
    }
  })

  let query = $state('')
  let sort = $state<InboxSort>(DEFAULT_INBOX_SORT)
  let searchLimit = $state(SEARCH_PAGE)
  let searchInput = $state<HTMLInputElement | null>(null)
  let searchFocused = $state(false)
  let focusedIndex = $state(0)
  let listEl = $state<HTMLDivElement | null>(null)
  let filterMenuOpen = $state(false)
  let contextMenuCount = $state(0)
  let listFocus = $state<HTMLElement | null>(null)

  export function isHoldingDrawerOpen(): boolean {
    return searchFocused || !!listFocus || filterMenuOpen || contextMenuCount > 0
  }

  function trackContextMenu(open: boolean) {
    contextMenuCount += open ? 1 : -1
  }

  const loaded = $derived(isHostListed(null) || getMachines().some(({ id }) => isHostListed(id)))
  const items = $derived(
    buildInboxItems(getChatRows(), getActiveChats(), {
      folderLabel,
      isSpace: isSpaceFolder,
      machineName,
      isMachineConnected,
      isChatSelected: (folderPath, sessionId) =>
        getEffectivePaneLayout() !== 'tabs' && isChatSelected(folderPath, sessionId)
    })
  )
  const focusedFolderPath = $derived(getActiveFolderPath())
  const tree = $derived(
    buildProjectGroups({
      chats: items,
      projectRows: getProjectRows(),
      terminals: getActiveTerminals(),
      finishedTerminals: getAllFinishedTerminals(),
      openTabFolders: getOpenTabFolders(),
      localSpacePath: chatsHomeLabel(null),
      focusedFolderPath,
      sort,
      view: {
        isSpace: isSpaceFolder,
        isMachineConnected,
        preferChatExists: (host) => getChatListVersion(host) > getProjectListVersion(host)
      }
    })
  )

  const parsed = $derived(parseInboxQuery(query))
  const searching = $derived(query.trim() !== '')
  const matchedProjects = $derived.by(() => {
    if (!searching) return []
    return tree.all.filter((project) => matchesProjectGroup(project, parsed, machineName))
  })
  const matchedChats = $derived.by(() => {
    if (!searching) return []
    return sortInboxItems(
      items.filter((item) => matchesInboxItem(item, parsed, nowMs)),
      sort
    )
  })
  const visibleChats = $derived(matchedChats.slice(0, searchLimit))

  type SearchEntry =
    { kind: 'project'; key: string; project: ProjectGroup } | { kind: 'chat'; key: string; item: InboxItem }
  const searchEntries = $derived<SearchEntry[]>([
    ...matchedProjects.map((project) => ({ kind: 'project' as const, key: `project:${project.key}`, project })),
    ...visibleChats.map((item) => ({ kind: 'chat' as const, key: `chat:${item.key}`, item }))
  ])
  let activeIndex = $derived(searchEntries.length > 0 ? Math.min(focusedIndex, searchEntries.length - 1) : 0)

  // Fetch Git branches for every non-Space folder shown in the sidebar so non-default branches appear on chats.
  const watchedBriefFolders = $derived.by(() => {
    const folders = new Set<string>()
    for (const project of tree.all) {
      if (project.isSpace) continue
      for (const path of project.folderPaths) folders.add(path)
    }
    return [...folders]
  })

  $effect(() => {
    const folders = watchedBriefFolders
    untrack(() => {
      for (const folder of folders) ensureProjectBrief(folder)
    })
  })

  function resetSearchPosition() {
    searchLimit = SEARCH_PAGE
    focusedIndex = 0
  }

  function setQuery(next: string) {
    query = next
    resetSearchPosition()
  }

  function setSort(next: InboxSort) {
    sort = next
    resetSearchPosition()
  }

  function showDoneChats(project: ProjectGroup) {
    setQuery(formatProjectDoneQuery(project))
    void tick().then(() => {
      searchInput?.focus()
      listEl?.scrollTo({ top: 0 })
    })
  }

  const browseKeys = $derived.by(() => {
    if (searching) return []
    const keys: string[] = []
    const addProject = (project: ProjectGroup) => {
      if (!project.offline) keys.push(`project:${project.key}`)
      if (!isProjectCollapsed(project.key)) {
        for (const chat of project.chats) if (!chat.offline) keys.push(`chat:${chat.key}`)
      }
    }
    if (tree.space) addProject(tree.space)
    for (const group of tree.sections) {
      for (const project of group.projects) addProject(project)
    }
    return keys
  })

  function rowButton(key: string) {
    return listEl?.querySelector<HTMLElement>(`[data-nav-key="${CSS.escape(key)}"]`)
  }

  async function navigate(event: KeyboardEvent) {
    if (searching || event.altKey || event.ctrlKey || event.metaKey || event.defaultPrevented) return
    const target = event.target
    if (!(target instanceof HTMLElement) || (target !== listEl && !target.dataset.navKey)) return
    const key = logicalKey(event)
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(key) || !browseKeys.length) return
    event.preventDefault()
    const current = browseKeys.indexOf(target.dataset.navKey ?? '')
    const forward = key === 'ArrowDown' || key === 'Home'
    const next =
      current < 0 || key === 'Home' || key === 'End'
        ? browseKeys.at(forward ? 0 : -1)
        : browseKeys[current + (forward ? 1 : -1)]
    if (!next) return
    await tick()
    if (document.activeElement !== target && document.activeElement !== document.body) return
    const button = rowButton(next)
    button?.scrollIntoView({ block: 'nearest' })
    button?.focus()
  }

  $effect.pre(() => {
    tree
    if (listEl?.contains(document.activeElement)) void retainListFocus()
  })

  function rowRemoved(menuOpen: boolean) {
    if (menuOpen || (listFocus && !listFocus.isConnected)) void retainListFocus()
  }

  async function retainListFocus(blurred?: EventTarget | null) {
    await tick()
    if (blurred instanceof Node && blurred.isConnected) return
    if (document.activeElement === document.body) listEl?.focus({ preventScroll: true })
  }

  async function scrollFocusedRowIntoView(index: number) {
    await tick()
    const entry = searchEntries[index]
    if (entry) rowButton(entry.key)?.scrollIntoView({ block: 'nearest' })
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
    if (!searching || searchEntries.length === 0) return
    if (key === 'ArrowDown') {
      event.preventDefault()
      focusedIndex = (activeIndex + 1) % searchEntries.length
      void scrollFocusedRowIntoView(focusedIndex)
    } else if (key === 'ArrowUp') {
      event.preventDefault()
      focusedIndex = (activeIndex - 1 + searchEntries.length) % searchEntries.length
      void scrollFocusedRowIntoView(focusedIndex)
    } else if (key === 'Enter') {
      event.preventDefault()
      const entry = searchEntries[activeIndex]
      if (!entry) return
      if (entry.kind === 'project') {
        if (!entry.project.offline) void openFolder(entry.project.primaryFolderPath)
      } else if (!entry.item.offline) {
        void openChat(entry.item)
      }
    }
  }
</script>

{#snippet projectBlock(project: ProjectGroup)}
  {@const collapsed = isProjectCollapsed(project.key)}
  <div class="flex flex-col">
    <ProjectGroupRow {project} {collapsed} onShowDone={showDoneChats} onContextMenuOpenChange={trackContextMenu} />
    {#if !collapsed && project.chats.length}
      {#each project.chats as item (item.key)}
        <InboxRow
          {item}
          {nowMs}
          searching={false}
          branch={getProjectBranch(item.folderPath, item.folderPath === focusedFolderPath)}
          onRemove={rowRemoved}
          onContextMenuOpenChange={trackContextMenu}
        />
      {/each}
    {/if}
  </div>
{/snippet}

<!-- Search & filter bar -->
<div class="shrink-0 border-b border-edge px-2 py-1.5">
  <SearchInput
    bind:value={() => query, setQuery}
    bind:ref={searchInput}
    placeholder="Search projects and chats"
    aria-label="Search projects and chats"
    class="h-7 bg-ground py-1 pr-7 text-sm max-md:h-9 max-md:text-xl"
    spellcheck={false}
    onfocus={() => (searchFocused = true)}
    onblur={() => (searchFocused = false)}
    onkeydown={searchKeydown}
  >
    <InboxFilterMenu
      bind:open={filterMenuOpen}
      {query}
      {parsed}
      {sort}
      active={searching || sort !== DEFAULT_INBOX_SORT}
      {items}
      onQueryChange={setQuery}
      onSortChange={setSort}
    />
  </SearchInput>
</div>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  bind:this={listEl}
  class="@container min-h-0 flex-1 overflow-x-hidden overflow-y-auto pb-2 focus-visible:shadow-focus-ring focus-visible:outline-none"
  role="region"
  aria-label="Projects and chats"
  aria-keyshortcuts={searching ? undefined : 'ArrowUp ArrowDown Home End'}
  tabindex={searching ? -1 : 0}
  onkeydown={navigate}
  onfocusin={(event) => (listFocus = event.target as HTMLElement)}
  onfocusout={(event) => {
    listFocus = null
    if (!event.relatedTarget) void retainListFocus(event.target)
  }}
>
  <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
    {#if !loaded}
      <SidebarNote>Loading chats…</SidebarNote>
    {:else if searching}
      {#if !searchEntries.length}
        <SidebarNote>No matching projects or chats</SidebarNote>
      {:else}
        {#if matchedProjects.length}
          <SidebarDivision title="Projects" on="surface" compact border={false}>
            {#snippet titleExtra()}
              <span class="font-mono text-xs text-subtle tabular-nums">{matchedProjects.length}</span>
            {/snippet}
            {#each matchedProjects as project, idx (project.key)}
              <ProjectGroupRow
                {project}
                collapsed={isProjectCollapsed(project.key)}
                kbdFocused={searchFocused && idx === activeIndex}
                onShowDone={showDoneChats}
                onContextMenuOpenChange={trackContextMenu}
              />
            {/each}
          </SidebarDivision>
        {/if}
        {#if matchedChats.length}
          <SidebarDivision title="Chats" on="surface" compact border={matchedProjects.length > 0}>
            {#snippet titleExtra()}
              <span class="font-mono text-xs text-subtle tabular-nums">{matchedChats.length}</span>
            {/snippet}
            {#each visibleChats as item, idx (item.key)}
              <InboxRow
                {item}
                {nowMs}
                searching={true}
                branch={getProjectBranch(item.folderPath, item.folderPath === focusedFolderPath)}
                needles={parsed.texts}
                kbdFocused={searchFocused && matchedProjects.length + idx === activeIndex}
                onRemove={rowRemoved}
                onContextMenuOpenChange={trackContextMenu}
              />
            {/each}
            {#if matchedChats.length > visibleChats.length}
              <SidebarRow
                density="compact"
                tone="muted"
                on="surface"
                divider={false}
                onclick={() => (searchLimit += SEARCH_PAGE)}
              >
                Show more ({matchedChats.length - visibleChats.length} remaining)
              </SidebarRow>
            {/if}
          </SidebarDivision>
        {/if}
      {/if}
    {:else}
      {#if tree.space}
        <div class="py-1.5">
          {@render projectBlock(tree.space)}
        </div>
      {/if}
      {#each tree.sections as { section, projects }, index (section)}
        <SidebarDivision
          title={PROJECT_SECTIONS[section]}
          on="surface"
          compact
          border={tree.space !== null || index > 0}
        >
          {#snippet titleExtra()}
            <span class="font-mono text-xs text-subtle tabular-nums">{projects.length}</span>
          {/snippet}
          <div class="flex flex-col gap-1">
            {#each projects as project (project.key)}
              {@render projectBlock(project)}
            {/each}
          </div>
        </SidebarDivision>
      {/each}
    {/if}
  </Tooltip.Provider>
</div>
