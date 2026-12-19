<script lang="ts">
  import { tick } from 'svelte'
  import { SearchInput } from '$lib/components/ui/input'
  import { Kbd } from '$lib/components/ui/kbd'
  import { SidebarNote, SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import { getActiveChats } from '$lib/features/active-work/state.svelte'
  import { locationLabel } from '$lib/features/locations'
  import { getMachines, machineName } from '$lib/features/machines/state.svelte'
  import { openChat } from '$lib/features/workbench/actions.svelte'
  import { isChatSelected } from '$lib/features/workbench/openItems.svelte'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { buildSessionItems, sections, sectionOf, type Section } from './items'
  import {
    DEFAULT_SESSION_SORT,
    matchesSessionItem,
    parseSessionQuery,
    sortSessionItems,
    type SessionSort
  } from './query'
  import SessionFilterMenu from './SessionFilterMenu.svelte'
  import SessionRow from './SessionRow.svelte'
  import { getChatRows, isHostListed, isConnected } from './state.svelte'

  const SEARCH_PAGE = 100
  const KBD_HINT_CLASS = 'h-4 min-w-4 px-1 text-2xs'
  let { onContextMenuOpen }: { onContextMenuOpen: () => void } = $props()
  let doneLimit = $state(5)
  let query = $state('')
  let sort = $state<SessionSort>(DEFAULT_SESSION_SORT)
  let searchLimit = $state(SEARCH_PAGE)
  let searchInput = $state<HTMLInputElement | null>(null)
  let searchFocused = $state(false)
  let focusedIndex = $state(0)
  let listEl = $state<HTMLDivElement | null>(null)
  let filterMenuOpen = $state(false)
  let contextMenuCount = $state(0)

  export function isHoldingDrawerOpen(): boolean {
    return searchFocused || filterMenuOpen || contextMenuCount > 0
  }

  function trackContextMenu(open: boolean) {
    contextMenuCount = Math.max(0, contextMenuCount + (open ? 1 : -1))
    if (open) onContextMenuOpen()
  }

  const loaded = $derived(isHostListed(null) || getMachines().some(({ id }) => isHostListed(id)))
  const items = $derived(
    buildSessionItems(getChatRows(), getActiveChats(), { locationLabel, machineName, isConnected, isChatSelected })
  )
  const parsed = $derived(parseSessionQuery(query))
  const searching = $derived(query.trim() !== '')
  const matches = $derived.by(() => {
    if (!searching) return []
    const now = Date.now()
    return sortSessionItems(
      items.filter((item) => matchesSessionItem(item, parsed, now)),
      sort
    )
  })
  const groups = $derived.by(() => {
    if (searching) return [{ title: 'Results', rows: matches, limit: searchLimit }]
    const grouped = Map.groupBy(items, sectionOf)
    return (Object.keys(sections) as Section[]).flatMap((key) => {
      const group = grouped.get(key)
      if (!group) return []
      const rows = sortSessionItems(group, sort)
      if (key === 'needs') rows.sort((a, b) => Number(b.tone === 'waiting') - Number(a.tone === 'waiting'))
      return [{ title: sections[key], rows, limit: key === 'done' ? doneLimit : rows.length }]
    })
  })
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
    if (!searching || visibleMatches.length === 0) return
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
      if (item && !item.offline) void openChat(item)
    }
  }
</script>

<!-- Search & filter bar -->
<div class="shrink-0 border-b border-edge px-2 py-1.5">
  <SearchInput
    bind:value={() => query, setQuery}
    bind:ref={searchInput}
    placeholder="is:needs host:… path:…"
    aria-label="Search chats"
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
      active={searching || sort !== DEFAULT_SESSION_SORT}
      {items}
      onQueryChange={setQuery}
      onSortChange={setSort}
    />
  </SearchInput>
</div>

<!-- Scrollable body -->
<div bind:this={listEl} class="min-h-0 flex-1 overflow-y-auto pb-2">
  <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
    {#if !loaded}
      <SidebarNote>Loading chats…</SidebarNote>
    {:else if searching && !matches.length}
      <SidebarNote>No matching chats</SidebarNote>
    {:else}
      {#each groups as { title, rows, limit }, index (title)}
        <SidebarDivision {title} on="surface" border={index > 0}>
          {#snippet titleExtra()}
            <span class="font-mono text-xs text-subtle tabular-nums">{rows.length}</span>
          {/snippet}
          {#each rows.slice(0, limit) as item, idx (item.key)}
            <SessionRow
              {item}
              variant={searching ? 'search' : item.done ? 'compact' : 'active'}
              needles={parsed.texts}
              kbdFocused={searching && searchFocused && idx === activeIndex}
              rowIndex={searching ? idx : undefined}
              onContextMenuOpenChange={trackContextMenu}
            />
          {/each}
          {#if rows.length > limit}
            <SidebarRow
              density="compact"
              tone="muted"
              on="surface"
              divider={false}
              onclick={() => (searching ? (searchLimit += SEARCH_PAGE) : (doneLimit += 20))}
            >
              Show more ({rows.length - limit} remaining)
            </SidebarRow>
          {/if}
        </SidebarDivision>
      {/each}
    {/if}
  </Tooltip.Provider>
</div>

{#if searching}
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
