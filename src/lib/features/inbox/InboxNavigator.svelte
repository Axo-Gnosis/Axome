<script lang="ts">
  import { tick } from 'svelte'
  import { SearchInput } from '$lib/components/ui/input'
  import { Kbd } from '$lib/components/ui/kbd'
  import { SidebarNote, SidebarRow } from '$lib/components/ui/sidebar-row'
  import { FixedHeightVirtualList } from '$lib/components/ui/virtual-list'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import { getActiveChats } from '$lib/features/active-work/state.svelte'
  import { getMachines, isMachineConnected, machineName } from '$lib/features/machines/state.svelte'
  import { openChat } from '$lib/features/workbench/state.svelte'
  import { isChatSelected } from '$lib/features/workbench/openItems.svelte'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import {
    buildInboxItems,
    DEFAULT_INBOX_SORT,
    groupInbox,
    sections,
    sortInboxItems,
    type InboxSort,
    type Section
  } from './items'
  import { matchesInboxItem, parseInboxQuery } from './query'
  import InboxFilterMenu from './InboxFilterMenu.svelte'
  import InboxRow, { rowHeight } from './InboxRow.svelte'
  import { getChatRows, isHostListed, locationLabel } from './state.svelte'

  const SEARCH_PAGE = 100
  const KBD_HINT_CLASS = 'h-4 min-w-4 px-1 text-2xs'

  let doneLimit = $state(5)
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
    buildInboxItems(getChatRows(), getActiveChats(), { locationLabel, machineName, isMachineConnected, isChatSelected })
  )
  const parsed = $derived(parseInboxQuery(query))
  const searching = $derived(query.trim() !== '')
  const matches = $derived.by(() => {
    if (!searching) return []
    const now = Date.now()
    return sortInboxItems(
      items.filter((item) => matchesInboxItem(item, parsed, now)),
      sort
    )
  })
  const visibleMatches = $derived(matches.slice(0, searchLimit))
  const groups = $derived.by(() => {
    if (searching) return [{ section: 'results' as const, rows: visibleMatches, total: matches.length }]
    return groupInbox(items, sort).map(({ section, rows }) => ({
      section,
      rows: section === 'done' ? rows.slice(0, doneLimit) : rows,
      total: rows.length
    }))
  })
  let activeIndex = $derived(visibleMatches.length > 0 ? Math.min(focusedIndex, visibleMatches.length - 1) : 0)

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

  const lists = $state<Partial<Record<Section, { scrollToIndex(index: number): void }>>>({})
  const browseRows = $derived(
    groups.flatMap(({ section, rows }) =>
      section === 'results' ? [] : rows.flatMap(({ key, offline }, index) => (offline ? [] : [{ key, section, index }]))
    )
  )

  function rowButton(key: string) {
    return listEl?.querySelector<HTMLElement>(`[data-inbox-key="${CSS.escape(key)}"]`)
  }

  async function navigate(event: KeyboardEvent) {
    if (searching || event.altKey || event.ctrlKey || event.metaKey || event.defaultPrevented) return
    const target = event.target
    if (!(target instanceof HTMLElement) || (target !== listEl && !target.dataset.inboxKey)) return
    const key = logicalKey(event)
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(key) || !browseRows.length) return
    event.preventDefault()
    const current = browseRows.findIndex((row) => row.key === target.dataset.inboxKey)
    const forward = key === 'ArrowDown' || key === 'Home'
    const next =
      current < 0 || key === 'Home' || key === 'End'
        ? browseRows.at(forward ? 0 : -1)
        : browseRows[current + (forward ? 1 : -1)]
    if (!next) return
    lists[next.section]?.scrollToIndex(next.index)
    await tick()
    if (document.activeElement === target || document.activeElement === document.body) rowButton(next.key)?.focus()
  }

  // WebKitGTK need not fire focusout when a control disappears. Check both
  // regrouping (including Show more) and virtual row eviction during scroll.
  $effect.pre(() => {
    groups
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
    const item = visibleMatches[index]
    if (item) rowButton(item.key)?.scrollIntoView({ block: 'nearest' })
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

<!-- The scroller needs a tab stop even when every mounted row is offline. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  bind:this={listEl}
  class="min-h-0 flex-1 overflow-y-auto pb-2 focus-visible:shadow-focus-ring focus-visible:outline-none"
  role="region"
  aria-label="Chat list"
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
    {:else if searching && !matches.length}
      <SidebarNote>No matching chats</SidebarNote>
    {:else}
      {#each groups as { section, rows, total }, index (section)}
        <SidebarDivision title={section === 'results' ? 'Results' : sections[section]} on="surface" border={index > 0}>
          {#snippet titleExtra()}
            <span class="font-mono text-xs text-subtle tabular-nums">{total}</span>
          {/snippet}
          {#if section === 'results'}
            {#each rows as item, idx (item.key)}
              <InboxRow
                {item}
                variant="search"
                needles={parsed.texts}
                kbdFocused={searchFocused && idx === activeIndex}
                onRemove={rowRemoved}
                onContextMenuOpenChange={trackContextMenu}
              />
            {/each}
          {:else}
            {@const variant = section === 'done' ? 'compact' : 'active'}
            <FixedHeightVirtualList
              bind:this={lists[section]}
              items={rows}
              rowHeight={rowHeight[variant]}
              threshold={0}
              key={(item) => item.key}
            >
              {#snippet row(item)}
                <InboxRow {item} {variant} onRemove={rowRemoved} onContextMenuOpenChange={trackContextMenu} />
              {/snippet}
            </FixedHeightVirtualList>
          {/if}
          {#if total > rows.length}
            <SidebarRow
              density="compact"
              tone="muted"
              on="surface"
              divider={false}
              onclick={() => (searching ? (searchLimit += SEARCH_PAGE) : (doneLimit += 20))}
            >
              Show more ({total - rows.length} remaining)
            </SidebarRow>
          {/if}
        </SidebarDivision>
      {/each}
    {/if}
  </Tooltip.Provider>
</div>

{#if searching || listFocus}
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
