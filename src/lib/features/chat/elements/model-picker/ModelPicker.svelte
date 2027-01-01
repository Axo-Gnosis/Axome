<!--
  @component
  ModelPicker — the one model chooser: a trigger and one single-column popover that sets
  the model, its reasoning effort and its service tier together. The list holds roles
  (as @chips) and models grouped by provider; the bottom dock holds the Rolling Eclipse
  Dial for thinking effort and a collapsible service-tier drawer. Used by the chat
  composer and the settings forms.

  Values are axo selectors, optionally with effort and tier suffixes.
  `''` is the "none" choice when `none` is given.

  Nothing changes until Use, Enter or a double-click: effort and tier are held
  for the selected row, and hovering only tints rows. From the search field,
  ↑ ↓ move the model list, ← → change thinking effort at any moment, Enter uses
  the selection, and Tab navigates normally to Tier, the slider, and Use.

  @param value - current selector, with its effort and tier suffixes
  @param models - available models
  @param loaded - false while the model list is still unknown; an unlisted value is then shown plainly, not as unavailable
  @param roles - roles offered first; omit where a role can't be chosen
  @param none - label of the empty choice (e.g. "Inherits @default"); omitted = no empty choice
  @param custom - offer typed model, role or suffix-only selectors that aren't listed
  @param variant - `ghost` (composer toolbar: effort glyph and model name) or `field` (form control)
  @param label - accessible name and tooltip
  @param effortDefault - label of a leading "no effort suffix" stop; omitted = an effort is always set
  @param tierDefault - label of a leading "no tier suffix" choice
  @param switchTier - the tier another model starts with: the current one when it `offers` it (default), always `keep`, or `reset` to Standard
  @param effectiveTier - the tier requests really use, when it can differ from the chosen one
  @param shortcutHint - the key that cycles effort without opening the picker
  @param note - a line tucked under the effort dial
  @param preview - what Use would save, shown in the footer in place of the summary
-->
<script lang="ts" module>
  import type { ChatServiceTier, ChatThinking } from '$lib/types/backend'

  /** What the picker hands back: a row, plus only the options that were changed here. */
  export interface ModelChoice {
    /** A model selector, `@role`, a typed selector, or `''` for the none choice. */
    selector: string
    /** `null` is the default stop; absent means effort was not touched. */
    effort?: ChatThinking | null
    /** `null` is the default choice; absent means tier was not touched. */
    tier?: ChatServiceTier | null
  }

  type ModelOptions = Pick<ModelChoice, 'effort' | 'tier'>
</script>

<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { Chip } from '$lib/components/ui/chip'
  import { tick, untrack, type Snippet } from 'svelte'
  import {
    commandGroupHeadingVariants,
    paletteEmptyVariants,
    PaletteSearch,
    paletteSurfaceVariants
  } from '$lib/components/ui/command'
  import { KeyHint } from '$lib/components/ui/kbd'
  import {
    PICKER_ROW_HEIGHT_PX,
    PickerFooter,
    PickerOption,
    pageRows,
    pickerIntent,
    stepIndex
  } from '$lib/components/ui/picker'
  import { FixedHeightVirtualList } from '$lib/components/ui/virtual-list'
  import { inputVariants } from '$lib/components/ui/input'
  import * as Popover from '$lib/components/ui/popover'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { formatTokens } from '$lib/features/chat/format'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatBackend, ChatModel, ChatModelRole } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { registerBackHandler } from '$lib/utils/backNavigation.svelte'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { isMobile } from '$lib/utils/viewport.svelte'
  import EffortGlyph from './EffortGlyph.svelte'
  import EffortSlider, { type EffortPreview } from './EffortSlider.svelte'
  import { pickerRows, type PickerRow } from './rows'
  import { ArrowDown01Icon, CheckIcon, FlashIcon } from '@hugeicons/core-free-icons'
  import {
    carriedTier,
    EFFORT_DESCRIPTIONS,
    isCrossBackend,
    nearestStopIndex,
    resolveSelector,
    SERVICE_TIERS,
    thinkingLevels,
    TIER_LABELS,
    type SelectorParts
  } from './selector'

  const THINKING_HINT = [{ keys: ['←', '→'], label: 'thinking' }] as const

  const modelPickerPopoverClass = paletteSurfaceVariants({
    class:
      'h-[min(32rem,var(--bits-popover-content-available-height,32rem))] w-96 max-w-[calc(100vw-1rem)] p-0 max-md:h-[min(34rem,80dvh)] max-md:w-[calc(100vw-1rem)]'
  })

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
    effortDefault,
    tierDefault,
    switchTier = 'offers',
    effectiveTier,
    currentBackend,
    hasHistory = false,
    canSwitchTier,
    availableThinking,
    shortcutHint,
    note,
    preview,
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
    effortDefault?: string
    tierDefault?: string
    switchTier?: 'offers' | 'keep' | 'reset'
    effectiveTier?: ChatServiceTier
    currentBackend?: ChatBackend
    hasHistory?: boolean
    canSwitchTier?: boolean
    availableThinking?: ChatThinking[]
    shortcutHint?: string
    note?: Snippet
    preview?: (choice: ModelChoice) => string | null
    onSelect: (choice: ModelChoice) => void
  } = $props()

  const id = $props.id()
  let search = $state('')
  let list: { scrollToIndex(index: number): void } | undefined = $state()
  let listHeight = $state(0)
  // The selected row by key, so it survives the list changing under it; null is the default row.
  let activeKey = $state<string | null>(null)
  // Options picked here, waiting for Use.
  let held = $state<ModelOptions>({})
  // Collapsible service-tier drawer inside the bottom dock.
  let tierOpen = $state(false)
  // Live effort while scrubbing the dial so the dock description updates smoothly.
  let effortPreview = $state<EffortPreview | null>(null)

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

  const rows = $derived(pickerRows({ models, roles, none, typed: offerTyped ? typed : null, search }))
  const selectedKey = $derived(
    currentRole ? `role:${currentRole.name}` : parts?.model ? `model:${parts.model}` : parts ? 'none' : null
  )
  // A current choice the list does not offer (a typed model, a suffix-only selector) still owns the dock.
  const unlisted = $derived(!!value && !typed && !!parts && !rows.some((row) => row.key === selectedKey))
  const activeIndex = $derived.by(() => {
    const found = rows.findIndex((row) => row.kind !== 'heading' && row.key === activeKey)
    if (found >= 0 || unlisted) return found
    return rows.findIndex((row) => row.kind !== 'heading')
  })

  /** What the dock describes: the highlighted row, or the current choice when it is not listed. */
  interface Subject {
    selector: string
    model: ChatModel | undefined
    /** The choice the chat or form holds now. */
    current: boolean
    title: string
    detail: string
    /** Effort and tier the row itself carries (a role's target, a typed suffix). */
    own: SelectorParts | null
  }

  $effect(() =>
    registerBackHandler({
      priority: 'popover',
      isActive: () => open,
      onBack: () => {
        open = false
      }
    })
  )

  function describe(model: ChatModel): string {
    return `${model.providerName}${model.via ? ` via ${model.via}` : ''} · ${formatTokens(model.contextWindow)} context`
  }

  function subjectOf(row: PickerRow | undefined): Subject | null {
    if (!row) {
      if (!unlisted || !parts) return null
      return {
        selector: parts.model,
        model: current,
        current: true,
        title: current?.name ?? (parts.model || none || 'No model'),
        detail: current ? describe(current) : parts.model && loaded ? 'Not in the model list' : '',
        own: null
      }
    }
    if (row.kind === 'heading') return null
    const isCurrent = row.key === selectedKey
    if (row.kind === 'model')
      return {
        selector: row.model.selector,
        model: row.model,
        current: isCurrent,
        title: row.model.name,
        detail: describe(row.model),
        own: null
      }
    if (row.kind === 'role') {
      const target = row.role.model ? resolveSelector(row.role.model, models) : null
      return {
        selector: `@${row.role.name}`,
        model: target?.model,
        current: isCurrent,
        title: `@${row.role.name}`,
        detail: roleTarget(row.role),
        own: target?.parts ?? null
      }
    }
    if (row.kind === 'typed') {
      const target = resolveSelector(row.value, models, roles)
      return {
        selector: row.value,
        model: target?.model,
        current: false,
        title: row.value,
        detail: target?.model ? describe(target.model) : 'Typed selector',
        own: target?.parts ?? null
      }
    }
    return { selector: '', model: undefined, current: isCurrent, title: none ?? 'None', detail: '', own: null }
  }

  const subject = $derived(subjectOf(rows[activeIndex]))
  const stops = $derived<readonly (ChatThinking | null)[]>([
    ...(effortDefault ? [null] : []),
    ...thinkingLevels(subject?.model, !!subject?.current, availableThinking ?? [])
  ])
  // Options picked here win, then the row's own; otherwise the current ones carry over to it.
  const effort = $derived(held.effort !== undefined ? held.effort : (subject?.own?.effort ?? parts?.effort ?? null))
  const shownEffort = $derived(effortPreview ? effortPreview.level : effort)
  const shownMax = $derived(effortPreview ? effortPreview.isMax : effort === 'max')

  const tier = $derived.by(() => {
    if (held.tier !== undefined) return held.tier
    if (subject?.current) return parts?.tier ?? null
    if (subject?.own?.tier) return subject.own.tier
    const now = parts?.tier ?? null
    return switchTier === 'keep' ? now : switchTier === 'reset' ? 'standard' : carriedTier(now, subject?.model)
  })
  const serviceTiers = $derived(subject?.model?.serviceTiers)
  const tierChoices = $derived(
    SERVICE_TIERS.filter((option) => option === 'standard' || serviceTiers?.[option] !== undefined)
  )
  const tierStops = $derived<readonly (ChatServiceTier | null)[]>([...(tierDefault ? [null] : []), ...tierChoices])
  const standardOnly = $derived(serviceTiers !== undefined && tierChoices.length === 1)
  const applied = $derived(subject?.current ? effectiveTier : undefined)
  const remembered = $derived(tier && applied && tier !== applied ? tier : null)
  const unoffered = $derived(serviceTiers !== undefined && !applied && !!tier && !tierChoices.includes(tier))
  const showTiers = $derived(canSwitchTier !== false && (tierStops.length > 1 || !!remembered || unoffered))
  const tierDrawerVisible = $derived(showTiers && (tierOpen || !!remembered || unoffered))
  const tierActive = $derived(!!tier && tier !== 'standard')
  const backendSwitchPreview = $derived.by(() => {
    if (!hasHistory || !isCrossBackend(currentBackend, subject?.model)) return null
    return 'Switches provider in this chat'
  })

  /** Holds options for the selected row until it is used. */
  function setOptions(next: ModelOptions) {
    if (disabled || !subject) return
    held = { ...held, ...next }
  }

  /** ← / → adjust reasoning effort immediately from the search field. */
  function stepEffort(delta: -1 | 1) {
    if (!stops.length) return
    const currentIdx = nearestStopIndex(stops, effort)
    const nextIdx = Math.max(0, Math.min(stops.length - 1, currentIdx + delta))
    setOptions({ effort: stops[nextIdx] ?? null })
  }

  /** What Use would hand back for the selected row: only the options changed here. */
  const pending = $derived<ModelChoice | null>(subject ? { selector: subject.selector, ...held } : null)

  /** Chooses row `index` with the options held for it, and closes. */
  function use(index: number) {
    const picked = subjectOf(rows[index])
    if (!picked) return
    const changed = held.effort !== undefined || held.tier !== undefined
    if (!picked.current || changed) onSelect({ selector: picked.selector, ...held })
    open = false
  }

  /** Selects row `index` and brings it into view: the nearest edge when it is drawn, centred when it is not. */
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

  function onPopoverKey(event: KeyboardEvent) {
    if (event.defaultPrevented || event.isComposing || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey)
      return
    const key = logicalKey(event)
    if (key === 'ArrowLeft') {
      event.preventDefault()
      stepEffort(-1)
    } else if (key === 'ArrowRight') {
      event.preventDefault()
      stepEffort(1)
    }
  }

  function onSearchKey(event: KeyboardEvent & { currentTarget: HTMLInputElement }) {
    const intent = pickerIntent(event, event.currentTarget, false)
    if (!intent || intent === 'in' || intent === 'out') return
    event.preventDefault()
    if (intent === 'act') {
      if (activeIndex >= 0 || unlisted) use(activeIndex)
      else open = false
      return
    }
    const next = stepIndex(
      intent,
      activeIndex,
      rows.length,
      (index) => rows[index].kind === 'heading',
      pageRows(listHeight)
    )
    if (next >= 0) activate(next)
  }

  $effect(() => {
    if (open) return
    search = ''
    held = {}
    tierOpen = false
    effortPreview = null
  })

  function revealChoice() {
    activeKey = untrack(() => selectedKey)
    const index = untrack(() => activeIndex)
    if (index >= 0) void tick().then(() => list?.scrollToIndex(index))
  }

  const unavailable = $derived(
    !current && !currentRole && !!value && (!parts || (loaded && !!parts.model))
      ? !parts
        ? 'invalid selector'
        : parts.model.startsWith('@')
          ? 'unknown role'
          : 'unavailable'
      : null
  )
</script>

{#snippet summary()}
  {#if currentRole}
    <Chip tone="accent" class="font-mono">{parts?.model}</Chip>
    <span class="truncate text-muted">{roleTarget(currentRole, parts ?? undefined)}</span>
  {:else if current}
    <span class="shrink-0 text-muted">{current.providerName} /</span>
    <span class="truncate text-bright">{current.name}</span>
    {#if current.via}<span class="shrink-0 text-xs text-subtle">via {current.via}</span>{/if}
    {#if parts?.effort}<span class="shrink-0 text-xs text-muted">· {parts.effort}</span>{/if}
    {#if parts?.tier && parts.tier !== 'standard'}
      <span class="shrink-0 text-xs text-muted">· {TIER_LABELS[parts.tier]}</span>
    {/if}
    <span class="shrink-0 text-xs text-subtle">{formatTokens(current.contextWindow)}</span>
  {:else if value}
    <span class="truncate">{value}</span>
    {#if unavailable}<span class="shrink-0 text-danger">· {unavailable}</span>{/if}
  {:else}
    <span class="truncate text-subtle italic">{none ?? 'Choose a model'}</span>
  {/if}
{/snippet}

<!-- The composer shows the effort gauge and the model; everything else is in the tooltip and the popover. -->
{#snippet compact()}
  <EffortGlyph level={parts?.effort ?? ''} size={16} class="shrink-0" />
  {#if currentRole}
    <Chip tone="accent" class="truncate font-mono">{parts?.model}</Chip>
  {:else if current}
    <span class="truncate">{current.name}</span>
  {:else if value}
    <span class={cn('truncate', unavailable && 'text-danger')}>{parts?.model || value}</span>
  {:else}
    <span class="truncate text-subtle italic">{none ?? 'Choose a model'}</span>
  {/if}
{/snippet}

{#snippet check(selected: boolean)}
  {#if selected}<Icon icon={CheckIcon} size={12} class="shrink-0 text-accent" />{/if}
{/snippet}

{#snippet row(item: PickerRow, index: number)}
  {#if item.kind === 'heading'}
    <!-- Headings share PICKER_ROW_HEIGHT_PX because the virtual list positions rows by index. -->
    <div
      role="presentation"
      style:height="{PICKER_ROW_HEIGHT_PX}px"
      class={cn(commandGroupHeadingVariants(), 'flex items-center py-0')}
    >
      <span class="uppercase" title={item.title}>{item.label}</span>
      {#if item.via}<span class="ms-1.5">via {item.via}</span>{/if}
      {#if item.origin}<span class="ms-2 font-mono">{item.origin}</span>{/if}
    </div>
  {:else}
    <PickerOption
      id={`${id}-row-${index}`}
      selected={index === activeIndex}
      onselect={() => {
        activeKey = item.key
      }}
      onact={() => use(index)}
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
        <span class="shrink-0 font-mono text-xs text-subtle tabular-nums">{formatTokens(item.model.contextWindow)}</span
        >
      {/if}
      {@render check(item.key === selectedKey)}
    </PickerOption>
  {/if}
{/snippet}

{#snippet tierChoice(option: ChatServiceTier | null, title: string, factor?: number)}
  {@const chosen = tier === option}
  {@const meta =
    option === null ? 'inherit' : option === 'flex' ? 'cheaper' : option === 'standard' ? 'default' : 'priority'}
  <button
    type="button"
    role="radio"
    aria-checked={chosen}
    {disabled}
    class={cn(
      'flex min-w-0 cursor-pointer flex-col items-center justify-center gap-0.5 rounded-md border px-2 py-1.5 text-center transition-colors duration-fast focus-visible:shadow-focus-ring focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50',
      chosen
        ? 'border-accent/45 bg-accent-bg text-bright'
        : 'border-edge bg-surface text-fg hover:bg-fg/6 hover:text-bright',
      option === null && 'italic'
    )}
    onmousedown={(event) => event.preventDefault()}
    onclick={() => setOptions({ tier: option })}
  >
    <span class="truncate text-sm font-medium">{title}</span>
    <span class={cn('font-mono text-2xs tabular-nums', chosen ? 'text-muted' : 'text-subtle')}>
      {#if factor !== undefined}{factor}× ·
      {/if}{meta}
    </span>
  </button>
{/snippet}

{#snippet dock(shown: Subject)}
  <div class="flex min-h-6 items-center justify-between gap-2">
    <div class="flex min-w-0 items-baseline gap-2">
      <span class="shrink-0 text-xs font-semibold tracking-wide text-muted uppercase">Thinking</span>
      <span class={cn('truncate text-xs', shownMax ? 'font-semibold text-warning-bright' : 'text-fg')}>
        {shownEffort ? EFFORT_DESCRIPTIONS[shownEffort] : (effortDefault ?? 'No effort set')}
      </span>
    </div>

    {#if showTiers}
      <button
        type="button"
        aria-expanded={tierDrawerVisible}
        aria-label="Service tier"
        {disabled}
        class={cn(
          'inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border px-2 text-xs font-medium transition-colors duration-fast focus-visible:shadow-focus-ring focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50',
          remembered || unoffered
            ? 'border-warning/45 bg-warning-bg text-warning-bright'
            : tierDrawerVisible
              ? 'border-accent/50 bg-accent-bg text-bright'
              : tierActive
                ? 'border-accent/40 bg-ground text-accent'
                : 'border-edge bg-ground text-muted hover:border-edge-strong hover:text-bright'
        )}
        onmousedown={(event) => event.preventDefault()}
        onclick={() => (tierOpen = !tierOpen)}
      >
        <Icon icon={FlashIcon} size={12} class="shrink-0" />
        <span>{tierActive && tier ? TIER_LABELS[tier] : 'Tier'}</span>
      </button>
    {/if}
  </div>

  {#if tierDrawerVisible}
    <fieldset {disabled} class="flex min-w-0 flex-col gap-1.5 rounded-lg border border-edge bg-ground p-1.5">
      <legend class="sr-only">Service tier</legend>
      {#if remembered && shown.model}
        <div class="rounded border border-warning/40 bg-warning-bg px-2 py-1.5 text-xs text-warning-bright">
          <p>
            {TIER_LABELS[remembered]} is remembered, but {shown.model.name}
            {standardOnly ? 'can only use Standard' : `cannot use ${TIER_LABELS[remembered]}`}. Requests use Standard.
          </p>
          <Button
            variant="text"
            size="xs"
            onmousedown={(event) => event.preventDefault()}
            onclick={() => setOptions({ tier: 'standard' })}
          >
            Use Standard
          </Button>
        </div>
      {/if}
      <div
        role="radiogroup"
        aria-label="Service tier"
        class={cn('grid gap-1.5', tierStops.length <= 3 ? 'auto-cols-fr grid-flow-col' : 'grid-cols-2')}
      >
        {#each tierStops as option (option ?? '')}
          {@render tierChoice(
            option,
            option ? TIER_LABELS[option] : (tierDefault ?? ''),
            option === null ? undefined : option === 'standard' ? 1 : serviceTiers?.[option]
          )}
        {/each}
      </div>
      {#if standardOnly && !remembered && !unoffered}
        <p class="px-0.5 text-xs text-muted">Standard only on this model.</p>
      {/if}
      {#if unoffered && tier}
        <p class="px-0.5 text-xs text-muted">{TIER_LABELS[tier]} is saved but isn't offered here.</p>
      {/if}
    </fieldset>
  {/if}

  <EffortSlider
    {stops}
    value={effort}
    defaultLabel={effortDefault}
    {disabled}
    onChange={(next) => setOptions({ effort: next })}
    onPreview={(next) => (effortPreview = next)}
  />

  {#if note}
    <div class="max-md:hidden">{@render note()}</div>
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
                class={cn('max-w-64 min-w-0 shrink gap-2', className)}
              >
                {@render compact()}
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
                <EffortGlyph level={parts?.effort ?? ''} size={16} class="shrink-0" />
                <Icon icon={ArrowDown01Icon} size={14} class="shrink-0 text-muted" />
              </button>
            {/if}
          {/snippet}
        </Popover.Trigger>
      {/snippet}
    </Tooltip.Trigger>
    {#if variant === 'ghost'}
      <Tooltip.Content>
        {label}
        {#if shortcutHint}<span class="block text-xs text-muted">Cycle reasoning effort ({shortcutHint})</span>{/if}
      </Tooltip.Content>
    {/if}
  </Tooltip.Root>

  <Popover.Content {side} {align} class={modelPickerPopoverClass} onkeydown={onPopoverKey}>
    <PaletteSearch onClose={isMobile() ? () => (open = false) : undefined}>
      {#snippet children(inputClass)}
        <input
          class={inputClass}
          role="combobox"
          aria-label={label}
          aria-expanded={true}
          aria-controls={`${id}-rows`}
          aria-activedescendant={activeIndex >= 0 ? `${id}-row-${activeIndex}` : undefined}
          aria-autocomplete="list"
          placeholder={roles ? 'Search models and roles…' : 'Search models…'}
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
      bind:clientHeight={listHeight}
      id={`${id}-rows`}
      role="listbox"
      aria-label={label}
      class="min-h-0 min-w-0 flex-1 overflow-x-hidden overflow-y-auto p-1"
    >
      {#if invalidTyped}
        <p role="status" class="px-2 py-1.5 text-sm text-danger-bright">Invalid model selector</p>
      {:else if !rows.length}
        <p class={paletteEmptyVariants()}>No matches</p>
      {/if}
      <FixedHeightVirtualList
        bind:this={list}
        items={rows}
        rowHeight={PICKER_ROW_HEIGHT_PX}
        key={(row) => row.key}
        {row}
      />
    </div>
    {#if subject}
      <aside
        data-slot="model-options"
        aria-label="Model options"
        class="flex shrink-0 flex-col gap-2.5 border-t border-edge bg-surface px-3 pt-2.5 pb-3"
      >
        {@render dock(subject)}
      </aside>
    {/if}
    <PickerFooter hints={THINKING_HINT}>
      {#snippet target()}
        {#if pending && preview}
          {@const saved = preview(pending)}
          {#if saved === null}<span class="text-danger">These options can't be saved for this model</span>
          {:else if saved === ''}Clears this setting
          {:else}Saved as <span class="font-mono text-fg">{saved}</span>{/if}
        {:else if backendSwitchPreview}
          <span class="text-accent">{backendSwitchPreview}</span>
        {:else if subject}
          <span class="text-fg">{subject.title}</span>
          {#if shownEffort}· {shownEffort}{/if}
          {#if tier && showTiers}· {TIER_LABELS[tier]}{/if}
        {/if}
      {/snippet}
      {#snippet actions()}
        <Button
          variant="accent"
          size="xs"
          disabled={disabled || (activeIndex < 0 && !unlisted)}
          onclick={() => use(activeIndex)}
        >
          Use
          <KeyHint keys="↵" class="text-on-accent/70 max-md:hidden touch:hidden" />
        </Button>
      {/snippet}
    </PickerFooter>
  </Popover.Content>
</Popover.Root>
