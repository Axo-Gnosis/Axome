<!--
  @component
  ModelPicker — the one model chooser: a trigger showing the current choice
  and a searchable popover listing roles (as @chips) and models grouped by
  provider. Used by the chat composer and the agent settings.

  Values are axo selectors, optionally with effort and tier suffixes.
  `''` is the "none" choice when `none` is given.

  @param value - current selector
  @param models - available models
  @param loaded - false while the model list is still unknown; an unlisted value is then shown plainly, not as unavailable
  @param roles - roles offered first; omit where a role can't be chosen
  @param none - label of the empty choice (e.g. "Inherits @default"); omitted = no empty choice
  @param custom - offer typed model, role or suffix-only selectors that aren't listed
  @param variant - `ghost` (composer toolbar) or `field` (form control)
  @param label - accessible name and tooltip
-->
<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { Chip } from '$lib/components/ui/chip'
  import { tick, untrack } from 'svelte'
  import {
    commandGroupHeadingVariants,
    commandItemVariants,
    paletteEmptyVariants,
    PaletteFooter,
    PaletteSearch,
    paletteSurfaceVariants
  } from '$lib/components/ui/command'
  import { FixedHeightVirtualList } from '$lib/components/ui/virtual-list'
  import { inputVariants } from '$lib/components/ui/input'
  import * as Popover from '$lib/components/ui/popover'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { formatTokens } from '$lib/features/chat/format'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatModel, ChatModelRole } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { pickerRows, type PickerRow } from './rows'
  import { ArrowDown01Icon, CheckIcon } from '@hugeicons/core-free-icons'
  import { resolveSelector, TIER_LABELS, type SelectorParts } from './selector'

  let {
    value,
    models,
    loaded = true,
    roles,
    none,
    custom = false,
    variant = 'field',
    label,
    open = $bindable(false),
    disabled = false,
    side = 'bottom',
    align = 'start',
    class: className,
    onSelect
  }: {
    value: string
    models: ChatModel[]
    loaded?: boolean
    roles?: ChatModelRole[]
    none?: string
    custom?: boolean
    variant?: 'ghost' | 'field'
    label: string
    open?: boolean
    disabled?: boolean
    side?: 'top' | 'bottom'
    align?: 'start' | 'end'
    class?: string
    onSelect: (value: string) => void
  } = $props()

  // One height for every row, headings included: the virtual list positions rows by index.
  const ROW_HEIGHT_PX = 28
  const id = $props.id()
  let search = $state('')
  let list: { scrollToIndex(index: number): void } | undefined = $state()
  // The highlighted row by key, so it survives the list changing under it; null is the first choosable row.
  let activeKey = $state<string | null>(null)

  const resolved = $derived(resolveSelector(value, models, roles))
  const parts = $derived(resolved?.parts ?? null)
  const current = $derived(resolved?.model)
  const currentRole = $derived(resolved?.role)
  const typed = $derived(search.trim())
  const typedParts = $derived(resolveSelector(typed, models)?.parts ?? null)
  const invalidTyped = $derived(
    custom && !!typed && (!typedParts || (typedParts.model.startsWith('@') && roles === undefined))
  )
  const offerTyped = $derived(
    custom &&
      !!typed &&
      !invalidTyped &&
      !models.some((model) => model.selector === typed) &&
      !roles?.some((role) => `@${role.name}` === typed)
  )

  function roleTarget(role: ChatModelRole, overrides?: SelectorParts): string {
    const target = role.model ? resolveSelector(role.model, models) : null
    const effort = overrides?.effort ?? target?.parts.effort
    const tier = overrides?.tier ?? target?.parts.tier
    const name = target?.model?.name ?? (target ? target.parts.model || "Chat's model" : (role.model ?? 'Not set'))
    const via = target?.model?.via
    return `${name}${via ? ` via ${via}` : ''}${effort ? ` · ${effort}` : ''}${tier && tier !== 'standard' ? ` · ${TIER_LABELS[tier]}` : ''}`
  }

  function choose(next: string) {
    onSelect(next)
    open = false
  }

  const rows = $derived(pickerRows({ models, roles, none, typed: offerTyped ? typed : null, search }))
  const selectedKey = $derived(
    currentRole ? `role:${currentRole.name}` : parts?.model ? `model:${parts.model}` : value === '' ? 'none' : null
  )
  const activeIndex = $derived.by(() => {
    const found = rows.findIndex((row) => row.kind !== 'heading' && row.key === activeKey)
    return found >= 0 ? found : rows.findIndex((row) => row.kind !== 'heading')
  })

  function pick(row: PickerRow) {
    if (row.kind === 'none') choose('')
    else if (row.kind === 'typed') choose(row.value)
    else if (row.kind === 'role') choose(`@${row.role.name}`)
    else if (row.kind === 'model') choose(row.model.selector)
  }

  /** Highlights row `index` and brings it into view: the nearest edge when it is drawn, centred when it is not. */
  function activate(index: number) {
    const row = rows[index]
    if (!row || row.kind === 'heading') return
    activeKey = row.key
    void tick().then(() => {
      const element = document.getElementById(`${id}-row-${index}`)
      if (element) element.scrollIntoView({ block: 'nearest' })
      else list?.scrollToIndex(index)
    })
  }

  /** The next choosable row from `from` in `step` direction, or -1. */
  function choosable(from: number, step: 1 | -1): number {
    for (let index = from; index >= 0 && index < rows.length; index += step) {
      if (rows[index].kind !== 'heading') return index
    }
    return -1
  }

  function onSearchKey(event: KeyboardEvent) {
    if (event.isComposing) return
    const key = event.key
    const down = key === 'ArrowDown' || (event.ctrlKey && (key === 'n' || key === 'j'))
    const up = key === 'ArrowUp' || (event.ctrlKey && (key === 'p' || key === 'k'))
    if (key === 'Enter') {
      event.preventDefault()
      if (rows[activeIndex]) pick(rows[activeIndex])
      return
    }
    if (!down && !up) return
    event.preventDefault()
    const step = down ? 1 : -1
    let target: number
    if (event.metaKey) target = choosable(down ? rows.length - 1 : 0, down ? -1 : 1)
    else if (event.altKey) {
      // The first choosable row of the next or previous group.
      const headings = rows.flatMap((row, index) => (row.kind === 'heading' ? [index] : []))
      const here = headings.findLastIndex((index) => index <= activeIndex)
      const heading = headings[here + step]
      target = heading === undefined ? -1 : choosable(heading, 1)
    } else target = choosable(activeIndex + step, step)
    if (target >= 0) activate(target)
  }

  $effect(() => {
    if (!open) search = ''
  })

  function revealChoice() {
    activeKey = untrack(() => selectedKey)
    const index = untrack(() => activeIndex)
    if (index >= 0) void tick().then(() => list?.scrollToIndex(index))
  }
</script>

{#snippet summary()}
  {#if currentRole}
    <Chip tone="accent" class="font-mono">{value}</Chip>
    {#if variant === 'field'}
      <span class="truncate text-muted">{roleTarget(currentRole, parts ?? undefined)}</span>
    {/if}
  {:else if current}
    {#if variant === 'field'}<span class="shrink-0 text-muted">{current.providerName} /</span>{/if}
    <span class="truncate {variant === 'field' ? 'text-bright' : ''}">{current.name}</span>
    {#if current.via}<span class="shrink-0 text-xs text-subtle">via {current.via}</span>{/if}
    {#if parts?.effort}<span class="shrink-0 text-xs text-muted">· {parts.effort}</span>{/if}
    {#if parts?.tier && parts.tier !== 'standard'}
      <span class="shrink-0 text-xs text-muted">· {TIER_LABELS[parts.tier]}</span>
    {/if}
    {#if variant === 'field'}
      <span class="shrink-0 text-xs text-subtle">{formatTokens(current.contextWindow)}</span>
    {/if}
  {:else if value}
    <span class="truncate">{value}</span>
    {#if !parts}
      <span class="shrink-0 text-danger">· invalid selector</span>
    {:else if loaded && parts.model}
      <span class="shrink-0 text-danger">· {parts.model.startsWith('@') ? 'unknown role' : 'unavailable'}</span>
    {/if}
  {:else}
    <span class="truncate text-subtle italic">{none ?? 'Choose a model'}</span>
  {/if}
{/snippet}

{#snippet check(selected: boolean)}
  {#if selected}<Icon icon={CheckIcon} size={12} class="shrink-0 text-accent" />{/if}
{/snippet}

{#snippet row(item: PickerRow, index: number)}
  {#if item.kind === 'heading'}
    <div
      role="presentation"
      style:height="{ROW_HEIGHT_PX}px"
      class={cn(commandGroupHeadingVariants(), 'flex items-center py-0')}
    >
      <span class="uppercase" title={item.title}>{item.label}</span>
      {#if item.via}<span class="ms-1.5">via {item.via}</span>{/if}
      {#if item.origin}<span class="ms-2 font-mono">{item.origin}</span>{/if}
    </div>
  {:else}
    {@const active = index === activeIndex}
    <button
      type="button"
      role="option"
      id={`${id}-row-${index}`}
      tabindex="-1"
      aria-selected={active}
      data-selected={active ? '' : undefined}
      style:height="{ROW_HEIGHT_PX}px"
      class={cn(commandItemVariants(), 'w-full min-w-0 py-0 text-left')}
      onpointermove={() => {
        if (!active) activeKey = item.key
      }}
      onmousedown={(event) => event.preventDefault()}
      onclick={() => pick(item)}
    >
      {#if item.kind === 'none'}
        <span class="flex-1 text-muted italic">{none}</span>
      {:else if item.kind === 'typed'}
        <span class="flex-1 truncate">Use <span class="font-mono text-bright">{item.value}</span></span>
      {:else if item.kind === 'role'}
        <Chip tone="accent" class="font-mono">@{item.role.name}</Chip>
        <span class="min-w-0 flex-1 truncate text-xs text-muted">{roleTarget(item.role)}</span>
      {:else}
        <span class="min-w-0 flex-1 truncate">{item.model.name}</span>
        <span class="shrink-0 text-xs text-subtle">{formatTokens(item.model.contextWindow)}</span>
      {/if}
      {@render check(item.key === selectedKey)}
    </button>
  {/if}
{/snippet}

<Popover.Root bind:open>
  <Tooltip.Root>
    <Tooltip.Trigger {disabled}>
      {#snippet child({ props: tooltipProps })}
        <Popover.Trigger {...tooltipProps} {disabled}>
          {#snippet child({ props })}
            {#if variant === 'ghost'}
              <Button
                {...props}
                data-slot="model-picker"
                variant="ghost"
                size="sm"
                aria-label={label}
                {disabled}
                class={cn('max-w-64 hover:bg-raised', className)}
              >
                {@render summary()}
                <Icon icon={ArrowDown01Icon} size={12} />
              </Button>
            {:else}
              <button
                {...props}
                type="button"
                data-slot="model-picker"
                aria-label={label}
                {disabled}
                class={cn(
                  inputVariants(),
                  'flex min-w-0 cursor-pointer items-center gap-1.5 text-left disabled:cursor-not-allowed disabled:opacity-50 data-[state=open]:border-accent',
                  className
                )}
              >
                <span class="flex min-w-0 flex-1 items-center gap-1.5">{@render summary()}</span>
                <Icon icon={ArrowDown01Icon} size={14} class="shrink-0 text-muted" />
              </button>
            {/if}
          {/snippet}
        </Popover.Trigger>
      {/snippet}
    </Tooltip.Trigger>
    {#if variant === 'ghost'}<Tooltip.Content>{label}</Tooltip.Content>{/if}
  </Tooltip.Root>

  <Popover.Content {side} {align} class={paletteSurfaceVariants({ class: 'w-104 p-0' })}>
    <PaletteSearch>
      {#snippet children(inputClass)}
        <input
          class={inputClass}
          role="combobox"
          aria-label={label}
          aria-expanded={true}
          aria-controls={`${id}-rows`}
          aria-activedescendant={activeIndex >= 0 ? `${id}-row-${activeIndex}` : undefined}
          aria-autocomplete="list"
          placeholder="Search models and roles…"
          spellcheck={false}
          autocomplete="off"
          value={search}
          oninput={(event) => {
            search = event.currentTarget.value
            activeKey = null
            void tick().then(() => list?.scrollToIndex(0))
          }}
          onkeydown={onSearchKey}
        />
      {/snippet}
    </PaletteSearch>
    <div
      {@attach revealChoice}
      id={`${id}-rows`}
      role="listbox"
      aria-label={label}
      class="max-h-80 overflow-x-hidden overflow-y-auto p-1"
    >
      {#if invalidTyped}
        <p role="status" class="px-2 py-1.5 text-sm text-danger-bright">Invalid model selector</p>
      {:else if !rows.length}
        <p class={paletteEmptyVariants()}>No matches</p>
      {/if}
      <FixedHeightVirtualList bind:this={list} items={rows} rowHeight={ROW_HEIGHT_PX} key={(row) => row.key} {row} />
    </div>
    <PaletteFooter hints={[{ keys: ['↵'], label: 'select' }]} />
  </Popover.Content>
</Popover.Root>
