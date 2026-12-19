<script lang="ts">
  import { iconButtonVariants } from '$lib/components/ui/button'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { SearchInput } from '$lib/components/ui/input'
  import { ToggleChip } from '$lib/components/ui/toggle-chip'
  import { modelName } from '$lib/features/chat/format'
  import { getMachines, machineName } from '$lib/features/machines/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { hasToken, toggleToken } from '$lib/utils/queryTokens'
  import { FilterIcon } from '@hugeicons/core-free-icons'
  import type { SessionItem } from './items'
  import { machineKey, modelKey, type SessionQuery, type SessionSort } from './query'

  const STATUS_TOKENS: ReadonlyArray<readonly [string, string]> = [
    ['is:pinned', 'Pinned'],
    ['is:needs', 'Needs You'],
    ['is:working', 'Working'],
    ['is:done', 'Done']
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

  let {
    open = $bindable(false),
    query,
    parsed,
    sort,
    active,
    items,
    onQueryChange,
    onSortChange
  }: {
    open?: boolean
    query: string
    parsed: SessionQuery
    sort: SessionSort
    active: boolean
    items: readonly SessionItem[]
    onQueryChange: (query: string) => void
    onSortChange: (sort: SessionSort) => void
  } = $props()

  let modelSearch = $state('')
  let modelSearchInput = $state<HTMLInputElement | null>(null)

  const machineOptions = $derived(
    [machineName(null), ...getMachines().map(({ name }) => name)].map((label) => ({
      label,
      token: 'host:' + machineKey(label)
    }))
  )
  const selectedMachines = $derived(parsed.hosts.length)

  let modelOptions = $derived.by(() => {
    const seen = new Map<string, string>()
    for (const item of items) {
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

  function flipToken(token: string, exclusivePrefix?: string) {
    onQueryChange(toggleToken(query, token, exclusivePrefix))
  }

  function modelSearchKeydown(event: KeyboardEvent) {
    const key = logicalKey(event)
    if (key === 'Escape' || key === 'Tab') return
    event.stopPropagation()
    if (key !== 'ArrowDown') return
    event.preventDefault()
    modelSearchInput?.closest('[role="menu"]')?.querySelector<HTMLElement>('[role="menuitemcheckbox"]')?.focus()
  }
</script>

<DropdownMenu.Root bind:open>
  <DropdownMenu.Trigger
    class={cn(iconButtonVariants(), 'absolute top-1/2 right-0.5 size-6 -translate-y-1/2', active && 'text-accent')}
    aria-label="Filter and sort chats"
  >
    <Icon icon={FilterIcon} size={12} />
  </DropdownMenu.Trigger>
  <DropdownMenu.Content class="min-w-[240px]" align="end">
    <DropdownMenu.Group>
      <DropdownMenu.GroupHeading>Status</DropdownMenu.GroupHeading>
      <div class="flex flex-wrap gap-1 px-3 py-1">
        {#each STATUS_TOKENS as [token, label] (token)}
          <ToggleChip class="font-sans text-xs" pressed={hasToken(query, token)} onclick={() => flipToken(token)}
            >{label}</ToggleChip
          >
        {/each}
      </div>
    </DropdownMenu.Group>
    <DropdownMenu.Separator />
    <DropdownMenu.Group>
      <DropdownMenu.GroupHeading>When</DropdownMenu.GroupHeading>
      <div class="flex items-center gap-1 px-3 py-1">
        {#each WHEN_CHIPS as [token, label] (token)}
          <ToggleChip
            class="flex-1 font-sans text-xs"
            pressed={hasToken(query, token)}
            onclick={() => flipToken(token, 'when:')}
          >
            {label}
          </ToggleChip>
        {/each}
      </div>
    </DropdownMenu.Group>

    {#if machineOptions.length > 0}
      <DropdownMenu.Separator />
      <DropdownMenu.Sub>
        <DropdownMenu.SubTrigger>
          <span>Machine</span>
          {#if selectedMachines > 0}<DropdownMenu.Shortcut>{selectedMachines}</DropdownMenu.Shortcut>{/if}
        </DropdownMenu.SubTrigger>
        <DropdownMenu.SubContent class="w-56">
          <div class="max-h-64 overflow-y-auto">
            {#each machineOptions as option, index (index)}
              <DropdownMenu.CheckboxItem
                checked={hasToken(query, option.token)}
                onCheckedChange={() => flipToken(option.token)}
                closeOnSelect={false}
              >
                <span class="truncate">{option.label}</span>
              </DropdownMenu.CheckboxItem>
            {/each}
          </div>
        </DropdownMenu.SubContent>
      </DropdownMenu.Sub>
    {/if}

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
    <DropdownMenu.RadioGroup value={sort} onValueChange={(value) => onSortChange(value as SessionSort)}>
      <DropdownMenu.GroupHeading>Sort</DropdownMenu.GroupHeading>
      {#each SORT_MODES as mode (mode)}
        <DropdownMenu.RadioItem value={mode} closeOnSelect={false}>{SORT_LABEL[mode]}</DropdownMenu.RadioItem>
      {/each}
    </DropdownMenu.RadioGroup>
  </DropdownMenu.Content>
</DropdownMenu.Root>
