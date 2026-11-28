<!--
  @component
  SessionsSidebar — unified chronological session list for the active folder.
  Active sessions (working, waiting, failed, unread, live CLI/terminal PTYs)
  pin to the top; idle axo chats and CLI sessions share one timeline below
  (Today, Yesterday, This week, and collapsed older). One Issues-style search
  bar filters and sorts everything.
-->

<script lang="ts">
  import { tick, type Snippet } from 'svelte'
  import SidebarPanel from '$lib/features/app-shell/sidebar/SidebarPanel.svelte'
  import { Button, buttonVariants, iconButtonVariants } from '$lib/components/ui/button'
  import { ButtonGroup } from '$lib/components/ui/button-group'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { SearchInput } from '$lib/components/ui/input'
  import { Kbd } from '$lib/components/ui/kbd'
  import { Spinner } from '$lib/components/ui/progress'
  import { SidebarNote, SidebarRow } from '$lib/components/ui/sidebar-row'
  import { StatusDot, type StatusTone } from '$lib/components/ui/status-dot'
  import { ToggleChip } from '$lib/components/ui/toggle-chip'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { InfoTooltip } from '$lib/components/ui/tooltip'
  import {
    ChevronDownIcon,
    FilterIcon,
    MessagesSquareIcon,
    PlusIcon,
    TerminalIcon,
    TriangleAlertIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatTab, SessionTab, ShellTab } from '$lib/features/workbench/model'
  import { getActiveTabId, getTabs } from '$lib/features/workbench/state.svelte'
  import { getChatLiveSummary } from '$lib/features/chat/summaries.svelte'
  import { modelName } from '$lib/features/chat/format'
  import HarnessIcon from '$lib/features/sessions/harnesses/HarnessIcon.svelte'
  import { launchLabel, sessionBrand, svgUrl, type HarnessIconSource } from '$lib/features/sessions/harnesses/catalog'
  import { getLaunchOptions } from '$lib/features/sessions/harnesses/state.svelte'
  import { startShell } from '$lib/features/shells/service.svelte'
  import { getShellLaunchOptions } from '$lib/features/shells/state.svelte'
  import { cn } from '$lib/utils/cn'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { hasToken, toggleToken } from '$lib/utils/queryTokens'
  import {
    bucketTimelineItems,
    buildSessionItems,
    formatRowTime,
    formatSessionTimestamp,
    type SessionItem,
    type TimeBucket
  } from './items'
  import { matchesSessionItem, modelKey, parseSessionQuery, sortSessionItems, type SessionSort } from './query'
  import { countLiveAgents, newChat, openSessionItem, startSession } from './service.svelte'
  import { getSessionIndex } from './state.svelte'
  import SessionRow from './SessionRow.svelte'

  let { folderPath }: { folderPath: string } = $props()

  const OLDER_PAGE = 50
  const SEARCH_PAGE = 100
  const KBD_HINT_CLASS = 'h-4 min-w-4 px-1 text-2xs'
  const RECENT_BUCKETS: ReadonlyArray<readonly [string, 'today' | 'yesterday' | 'thisWeek']> = [
    ['Today', 'today'],
    ['Yesterday', 'yesterday'],
    ['This week', 'thisWeek']
  ]

  const STATUS_TOKENS: ReadonlyArray<readonly [string, string]> = [
    ['is:active', 'Active'],
    ['is:open', 'Open in a tab'],
    ['is:unread', 'Unread'],
    ['is:archived', 'Archived']
  ]
  const WHEN_CHIPS: ReadonlyArray<readonly [string, string]> = [
    ['when:today', 'Today'],
    ['when:week', 'Week'],
    ['when:month', 'Month']
  ]
  const SORT_LABEL: Record<SessionSort, string> = {
    'updated:desc': 'Updated — newest first',
    'updated:asc': 'Updated — oldest first',
    'messages:desc': 'Messages — most first'
  }
  const SORT_MODES = Object.keys(SORT_LABEL) as SessionSort[]

  // `query` is the single source of truth for filters; the funnel menu toggles
  // literal DSL tokens inside it (mirroring the Issues sidebar pattern).
  let query = $state('')
  let sort = $state<SessionSort>('updated:desc')
  let olderLimit = $state(0)
  let searchLimit = $state(SEARCH_PAGE)
  let modelSearch = $state('')
  let modelSearchInput = $state<HTMLInputElement | null>(null)
  let searchInput = $state<HTMLInputElement | null>(null)
  let searchFocused = $state(false)
  let focusedIndex = $state(0)
  let listEl = $state<HTMLDivElement | null>(null)
  let nowMs = $state(Date.now())

  let openTabs = $derived(
    getTabs().filter(
      (t): t is ChatTab | SessionTab | ShellTab =>
        (t.kind === 'chat' || t.kind === 'session' || t.kind === 'shell') && t.folderPath === folderPath
    )
  )
  let activeTabId = $derived(getActiveTabId())
  let liveAgents = $derived(countLiveAgents(folderPath))
  let index = $derived(getSessionIndex(folderPath))
  let indexedSessions = $derived(index.snapshot?.sessions ?? [])
  let sources = $derived(index.snapshot?.sources ?? [])
  let refreshing = $derived(index.loading || sources.some((source) => source.refreshing))
  let issues = $derived(
    sources.filter((source) => source.status === 'error' || source.status === 'missing' || source.message !== null)
  )
  let loadingInitial = $derived(
    index.snapshot === null
      ? index.loading
      : indexedSessions.length === 0 &&
          openTabs.length === 0 &&
          sources.some((source) => source.refreshing || source.status === 'pending')
  )

  let launchers = $derived(
    getLaunchOptions(folderPath)
      .filter((option) => option.status?.status === 'connected')
      .map(({ harness, preset, label }) => ({
        id: `${harness.id}:${preset ?? ''}`,
        harnessId: harness.id,
        preset,
        label,
        icon: svgUrl(harness.icon)
      }))
  )
  let shellLaunchers = $derived(getShellLaunchOptions(folderPath))

  let allItems = $derived(
    buildSessionItems({
      folderPath,
      tabs: openTabs,
      activeTabId,
      indexed: indexedSessions,
      getLiveSummary: (sessionId) => getChatLiveSummary(folderPath, sessionId),
      resolveBrand: (harnessId) => sessionBrand(folderPath, harnessId),
      nowMs
    })
  )

  // Keep unread relative ages fresh only while an unread session is visible in Active.
  let hasUnread = $derived(allItems.some((item) => item.tone === 'unread'))
  $effect(() => {
    if (!hasUnread) return
    nowMs = Date.now()
    const timer = setInterval(() => {
      nowMs = Date.now()
    }, 30_000)
    return () => clearInterval(timer)
  })

  let parsed = $derived(parseSessionQuery(query))
  let filtering = $derived(query.trim().length > 0)
  let flatMode = $derived(filtering || sort !== 'updated:desc')
  let buckets = $derived(bucketTimelineItems(allItems, nowMs))
  let hasTimelineBelowActive = $derived(
    buckets.today.length > 0 || buckets.yesterday.length > 0 || buckets.thisWeek.length > 0 || buckets.older.length > 0
  )
  let visibleOlder = $derived(olderLimit > 0 ? buckets.older.slice(0, olderLimit) : [])

  let matches = $derived(
    flatMode
      ? sortSessionItems(
          allItems.filter((item) => matchesSessionItem(item, parsed, nowMs)),
          sort
        )
      : []
  )
  let archivedCount = $derived(allItems.filter((item) => item.isArchived).length)
  let visibleMatches = $derived(matches.slice(0, searchLimit))
  let activeIndex = $derived(visibleMatches.length > 0 ? Math.min(focusedIndex, visibleMatches.length - 1) : 0)

  // Menu options come from what this folder's sessions actually hold.
  let agentOptions = $derived.by(() => {
    const seen = new Map<string, { label: string; kind: SessionItem['kind']; icon: SessionItem['icon'] }>()
    for (const item of allItems) {
      if (!seen.has(item.agentId)) {
        seen.set(item.agentId, { label: item.sourceLabel, kind: item.kind, icon: item.icon })
      }
    }
    return [...seen].map(([agentId, info]) => ({
      token: `agent:${agentId}`,
      ...info
    }))
  })
  let modelOptions = $derived.by(() => {
    const seen = new Map<string, string>()
    for (const item of allItems) {
      if (item.model && !seen.has(modelKey(item.model))) {
        seen.set(modelKey(item.model), modelName(item.model))
      }
    }
    return [...seen]
      .map(([key, label]) => ({ token: `model:${key}`, label }))
      .sort((a, b) => a.label.localeCompare(b.label))
  })
  let shownModels = $derived.by(() => {
    const needle = modelSearch.trim().toLowerCase()
    return needle ? modelOptions.filter((option) => option.label.toLowerCase().includes(needle)) : modelOptions
  })
  let selectedModels = $derived(parsed.models.length)
  let firstHarnessToken = $derived(
    agentOptions.find((option) => option.kind === 'harness')?.token ?? 'agent:claude_code'
  )

  function setQuery(next: string) {
    query = next
    searchLimit = SEARCH_PAGE
    focusedIndex = 0
  }

  function flipToken(token: string) {
    setQuery(toggleToken(query, token))
  }

  function flipWhenToken(token: string) {
    setQuery(toggleToken(query, token, 'when:'))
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
      const target = visibleMatches[activeIndex]
      if (target) openSessionItem(folderPath, target)
    }
  }

  // Keep menu typeahead inside the model search field; ArrowDown steps into the list.
  function modelSearchKeydown(event: KeyboardEvent) {
    const key = logicalKey(event)
    if (key === 'Escape' || key === 'Tab') return
    event.stopPropagation()
    if (key !== 'ArrowDown') return
    event.preventDefault()
    modelSearchInput?.closest('[role="menu"]')?.querySelector<HTMLElement>('[role="menuitemcheckbox"]')?.focus()
  }
</script>

<SidebarPanel title="Sessions">
  {#snippet titleExtra()}
    {#if refreshing}
      <Spinner size={11} class="text-muted" label="Refreshing session history" />
    {/if}
  {/snippet}

  {#snippet headerActions()}
    <InfoTooltip ariaLabel="About the sessions view" contentClass="w-80">
      <div class="space-y-2">
        <p class="font-medium text-bright">Sessions view</p>
        <p>
          Active sessions stay on top while working, waiting, failed, or unread. Idle chats and CLI sessions sit below
          by time. Click to open; right-click for actions.
        </p>
        <p class="font-medium text-bright">Search syntax</p>
        <ul class="space-y-1">
          <li><span class="font-mono text-accent">free text</span> — title, last message, model, branch</li>
          <li>
            <span class="font-mono text-accent">is:active</span>
            <span class="text-muted">/</span>
            <span class="font-mono text-accent">is:open</span>
            <span class="text-muted">/</span>
            <span class="font-mono text-accent">is:unread</span>
            <span class="text-muted">/</span>
            <span class="font-mono text-accent">is:archived</span>
          </li>
          <li>
            <span class="font-mono text-accent">agent:axo</span>
            <span class="text-muted">or harness id, e.g.</span>
            <span class="font-mono text-accent">{firstHarnessToken}</span>
          </li>
          <li><span class="font-mono text-accent">model:name</span> — model as listed</li>
          <li>
            <span class="font-mono text-accent">when:today</span>
            <span class="text-muted">/</span>
            <span class="font-mono text-accent">when:week</span>
            <span class="text-muted">/</span>
            <span class="font-mono text-accent">when:month</span>
          </li>
        </ul>
      </div>
    </InfoTooltip>

    <ButtonGroup>
      <Button variant="default" size="xs" class="h-6 gap-1 rounded px-2 text-xs" onclick={() => newChat(folderPath)}>
        <Icon icon={PlusIcon} size={11} />
        <span>New Chat</span>
      </Button>
      <DropdownMenu.Root>
        <DropdownMenu.Trigger
          data-slot="button"
          aria-label="More session options"
          class={cn(buttonVariants({ variant: 'default', size: 'xs' }), 'h-6 px-1.5 py-0 text-muted')}
        >
          <Icon icon={ChevronDownIcon} size={10} />
        </DropdownMenu.Trigger>
        <DropdownMenu.Content align="end">
          <DropdownMenu.Item onSelect={() => newChat(folderPath)}>
            <Icon icon={MessagesSquareIcon} size={14} />
            <span>New Chat</span>
          </DropdownMenu.Item>
          {#if launchers.length > 0}
            <DropdownMenu.Separator />
            {#each launchers as launcher (launcher.id)}
              <DropdownMenu.Item onSelect={() => startSession(folderPath, launcher.harnessId, launcher.preset)}>
                <HarnessIcon icon={launcher.icon} size={14} />
                <span>{launcher.label}</span>
              </DropdownMenu.Item>
            {/each}
          {/if}
          {#if shellLaunchers.length > 0}
            <DropdownMenu.Separator />
            {#each shellLaunchers as launcher (launcher.preset)}
              <DropdownMenu.Item onSelect={() => startShell(folderPath, launcher.preset)}>
                <Icon icon={TerminalIcon} size={14} />
                <span>{launcher.label}</span>
              </DropdownMenu.Item>
            {/each}
          {/if}
        </DropdownMenu.Content>
      </DropdownMenu.Root>
    </ButtonGroup>
  {/snippet}

  <div class="flex h-full min-h-0 flex-col bg-ground">
    <!-- Top unified search & filter bar -->
    <div class="shrink-0 border-b border-edge px-2.5 py-1.5">
      <SearchInput
        bind:value={() => query, setQuery}
        bind:ref={searchInput}
        placeholder="agent:axo is:active"
        aria-label="Search sessions"
        class="h-7 py-1 pr-7 text-sm"
        spellcheck={false}
        onfocus={() => (searchFocused = true)}
        onblur={() => (searchFocused = false)}
        onkeydown={searchKeydown}
      >
        <DropdownMenu.Root>
          <DropdownMenu.Trigger
            class={cn(
              iconButtonVariants(),
              'absolute top-1/2 right-0.5 size-6 -translate-y-1/2',
              flatMode && 'text-accent'
            )}
            aria-label="Filter and sort sessions"
          >
            <Icon icon={FilterIcon} size={12} />
          </DropdownMenu.Trigger>
          <DropdownMenu.Content class="min-w-[240px]" align="end">
            <DropdownMenu.Group>
              <DropdownMenu.GroupHeading>Status</DropdownMenu.GroupHeading>
              {#each STATUS_TOKENS as [token, label] (token)}
                <DropdownMenu.CheckboxItem
                  checked={hasToken(query, token)}
                  onCheckedChange={() => flipToken(token)}
                  closeOnSelect={false}
                >
                  <span class="font-mono text-2xs text-muted">{token}</span>
                  <span>{label}</span>
                </DropdownMenu.CheckboxItem>
              {/each}
            </DropdownMenu.Group>

            {#if agentOptions.length > 0}
              <DropdownMenu.Separator />
              <DropdownMenu.Group>
                <DropdownMenu.GroupHeading>Agent</DropdownMenu.GroupHeading>
                {#each agentOptions as option (option.token)}
                  <DropdownMenu.CheckboxItem
                    checked={hasToken(query, option.token)}
                    onCheckedChange={() => flipToken(option.token)}
                    closeOnSelect={false}
                  >
                    {#if option.kind === 'axo'}
                      <Icon icon={MessagesSquareIcon} size={13} class="text-accent" />
                    {:else if option.kind === 'shell'}
                      <Icon icon={TerminalIcon} size={13} />
                    {:else if option.icon}
                      <HarnessIcon icon={option.icon} size={13} />
                    {/if}
                    <span>{option.label}</span>
                    <span class="ms-auto font-mono text-2xs text-muted">{option.token}</span>
                  </DropdownMenu.CheckboxItem>
                {/each}
              </DropdownMenu.Group>
            {/if}

            <DropdownMenu.Separator />
            <DropdownMenu.Group>
              <DropdownMenu.GroupHeading>When</DropdownMenu.GroupHeading>
              <div class="flex items-center gap-1 px-3 py-1">
                {#each WHEN_CHIPS as [token, label] (token)}
                  <ToggleChip
                    class="flex-1 font-sans text-xs"
                    pressed={hasToken(query, token)}
                    onclick={() => flipWhenToken(token)}
                  >
                    {label}
                  </ToggleChip>
                {/each}
              </div>
            </DropdownMenu.Group>

            {#if modelOptions.length > 0}
              <DropdownMenu.Separator />
              <DropdownMenu.Sub onOpenChange={(open) => !open && (modelSearch = '')}>
                <DropdownMenu.SubTrigger>
                  <span>Model</span>
                  {#if selectedModels > 0}<DropdownMenu.Shortcut>{selectedModels}</DropdownMenu.Shortcut>{/if}
                </DropdownMenu.SubTrigger>
                <DropdownMenu.SubContent
                  class="w-60"
                  onOpenAutoFocus={(event) => {
                    event.preventDefault()
                    modelSearchInput?.focus()
                  }}
                >
                  <div class="px-1.5 pb-1">
                    <SearchInput
                      bind:value={modelSearch}
                      bind:ref={modelSearchInput}
                      placeholder="Filter models…"
                      aria-label="Filter models"
                      class="h-7 py-1 text-sm"
                      spellcheck={false}
                      onkeydown={modelSearchKeydown}
                    />
                  </div>
                  <div class="max-h-64 overflow-y-auto">
                    {#each shownModels as option (option.token)}
                      <DropdownMenu.CheckboxItem
                        checked={hasToken(query, option.token)}
                        onCheckedChange={() => flipToken(option.token)}
                        closeOnSelect={false}
                      >
                        <span class="truncate">{option.label}</span>
                      </DropdownMenu.CheckboxItem>
                    {:else}
                      <div class="px-3 py-1.5 text-muted">No matching models</div>
                    {/each}
                  </div>
                </DropdownMenu.SubContent>
              </DropdownMenu.Sub>
            {/if}

            <DropdownMenu.Separator />
            <DropdownMenu.RadioGroup
              value={sort}
              onValueChange={(value) => {
                sort = value as SessionSort
                searchLimit = SEARCH_PAGE
                focusedIndex = 0
              }}
            >
              <DropdownMenu.GroupHeading>Sort</DropdownMenu.GroupHeading>
              {#each SORT_MODES as mode (mode)}
                <DropdownMenu.RadioItem value={mode} closeOnSelect={false}>{SORT_LABEL[mode]}</DropdownMenu.RadioItem>
              {/each}
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Content>
        </DropdownMenu.Root>
      </SearchInput>
    </div>

    <!-- Unified scrollable list -->
    <div bind:this={listEl} class="min-h-0 flex-1 overflow-y-auto pb-2">
      {#if index.error}
        {@render statusLine('danger', index.error)}
      {/if}
      {#each issues as source (`${source.source.kind}:${source.source.kind === 'harness' ? `${source.source.harnessId}:${source.source.preset ?? ''}` : ''}`)}
        {@render statusLine(
          source.status === 'error' ? 'danger' : source.status === 'missing' ? 'waiting' : 'idle',
          `${source.source.kind === 'axo' ? 'axo' : launchLabel(sessionBrand(folderPath, source.source.harnessId).label, source.source.preset)}: ${source.message ?? 'Session listing failed'}`
        )}
      {/each}

      {#if loadingInitial}
        <SidebarNote>Loading session history…</SidebarNote>
      {:else if allItems.length === 0}
        {@render emptyFolder()}
      {:else}
        <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
          {#if flatMode}
            {#if matches.length === 0}
              <SidebarNote>No matching sessions</SidebarNote>
            {:else}
              {@render sectionHeading(filtering ? 'Results' : 'Sessions', matches.length, true)}
              {#each visibleMatches as item, idx (item.key)}
                <SessionRow
                  {folderPath}
                  {item}
                  variant="search"
                  timeLabel={formatSessionTimestamp(item.updatedAt, nowMs)}
                  needles={parsed.texts}
                  kbdFocused={searchFocused && idx === activeIndex}
                  rowIndex={idx}
                  {nowMs}
                />
              {/each}
              {#if matches.length > visibleMatches.length}
                <SidebarRow density="compact" tone="muted" divider={false} onclick={() => (searchLimit += SEARCH_PAGE)}>
                  Show more ({matches.length - visibleMatches.length} remaining)
                </SidebarRow>
              {/if}
            {/if}
          {:else if buckets.active.length === 0 && !hasTimelineBelowActive && archivedCount > 0}
            <SidebarNote>
              All {archivedCount}
              {archivedCount === 1 ? 'session is' : 'sessions are'} archived
            </SidebarNote>
            <SidebarRow density="compact" tone="muted" divider={false} onclick={() => setQuery('is:archived')}>
              Show archived
            </SidebarRow>
          {:else}
            {#if buckets.active.length > 0}
              {@render sectionHeading('Active', buckets.active.length, true, liveAgents > 1 ? sharedTree : undefined)}
              {#each buckets.active as item (item.key)}
                <SessionRow {folderPath} {item} variant="active" {nowMs} />
              {/each}
            {/if}

            {#if buckets.active.length > 0 && hasTimelineBelowActive}
              <div class="mt-1.5 border-t border-edge"></div>
            {/if}

            {#each RECENT_BUCKETS as [label, bucket] (bucket)}
              {#if buckets[bucket].length > 0}
                {@render timelineBucket(label, bucket, buckets[bucket])}
              {/if}
            {/each}

            {#if buckets.older.length > 0}
              {#if olderLimit === 0}
                <SidebarRow
                  density="compact"
                  tone="muted"
                  divider={false}
                  class="mt-0.5 text-xs text-subtle"
                  onclick={() => (olderLimit = OLDER_PAGE)}
                >
                  {buckets.older.length} older
                </SidebarRow>
              {:else}
                {@render timelineBucket('Older', 'older', visibleOlder)}
                {#if buckets.older.length > visibleOlder.length}
                  <SidebarRow
                    density="compact"
                    tone="muted"
                    divider={false}
                    class="text-xs text-subtle"
                    onclick={() => (olderLimit += OLDER_PAGE)}
                  >
                    {buckets.older.length - visibleOlder.length} more older
                  </SidebarRow>
                {/if}
              {/if}
            {/if}
          {/if}
        </Tooltip.Provider>
      {/if}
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
  </div>
</SidebarPanel>

{#snippet sharedTree()}
  <span
    class="ms-auto inline-flex items-center gap-1 font-normal tracking-normal text-warning normal-case"
    title="{liveAgents} agents share this working tree"
  >
    <Icon icon={TriangleAlertIcon} size={11} />
    <span>shared tree</span>
  </span>
{/snippet}

{#snippet sectionHeading(label: string, count?: number, top = false, extra?: Snippet)}
  <div
    class={cn(
      'flex h-6 items-center gap-1.5 px-2.5 text-2xs font-semibold tracking-wide text-subtle uppercase',
      top ? 'pt-1' : 'mt-1.5'
    )}
  >
    <span>{label}</span>
    {#if count !== undefined}
      <span class="font-mono font-medium">{count}</span>
    {/if}
    {#if extra}{@render extra()}{/if}
  </div>
{/snippet}

{#snippet timelineBucket(label: string, bucket: TimeBucket, items: ReadonlyArray<SessionItem>)}
  {@render sectionHeading(label)}
  {#each items as item (item.key)}
    <SessionRow
      {folderPath}
      {item}
      variant="compact"
      timeLabel={formatRowTime(item.updatedAt, bucket, nowMs)}
      {nowMs}
    />
  {/each}
{/snippet}

{#snippet statusLine(tone: StatusTone, message: string)}
  <SidebarNote class="h-auto min-h-6 items-start py-1">
    <StatusDot {tone} size="sm" class="mt-1" />
    <span class="min-w-0 flex-1 break-words">{message}</span>
  </SidebarNote>
{/snippet}

{#snippet launcherRow(label: string, onclick: () => void, icon: HarnessIconSource | null)}
  <SidebarRow density="compact" tone="muted" divider={false} {onclick}>
    {#if icon}
      <HarnessIcon {icon} size={12} />
    {:else}
      <Icon icon={TerminalIcon} size={12} />
    {/if}
    <span class="min-w-0 flex-1 truncate">{label}</span>
    <Icon icon={PlusIcon} size={11} class="shrink-0" />
  </SidebarRow>
{/snippet}

{#snippet emptyFolder()}
  <div class="flex flex-col gap-2.5 px-2.5 pt-3 pb-2">
    <p class="text-xs leading-relaxed text-muted">
      No sessions in this folder yet. Chats and CLI sessions you start here show up in this list, newest first.
    </p>
    <Button variant="accent" size="sm" class="w-full gap-1.5" onclick={() => newChat(folderPath)}>
      <Icon icon={PlusIcon} size={12} />
      <span>New Chat</span>
    </Button>
  </div>
  {#if launchers.length > 0 || shellLaunchers.length > 0}
    <div class="mt-1 border-t border-edge">
      {@render sectionHeading('Start a CLI or terminal')}
      {#each launchers as launcher (launcher.id)}
        {@render launcherRow(
          launcher.label,
          () => startSession(folderPath, launcher.harnessId, launcher.preset),
          launcher.icon
        )}
      {/each}
      {#each shellLaunchers as launcher (launcher.preset)}
        {@render launcherRow(launcher.label, () => startShell(folderPath, launcher.preset), null)}
      {/each}
    </div>
  {/if}
{/snippet}
