<!--
  @component
  ProviderDetail — drill-down page for one provider (`Providers / <Name>`).
  Holds its identity, status, credential actions, subscription usage (when the
  account reports it), and full-height searchable model checklist.
-->

<script lang="ts">
  import { untrack, type Snippet } from 'svelte'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import { CheckboxIndicator } from '$lib/components/ui/checkbox'
  import { Chip } from '$lib/components/ui/chip'
  import { SearchInput } from '$lib/components/ui/input'
  import { Spinner } from '$lib/components/ui/progress'
  import { StatusDot, type StatusTone } from '$lib/components/ui/status-dot'
  import UsageLimitRow from '$lib/features/accounts/UsageLimitRow.svelte'
  import { formatReset, formatUpdatedAge, formatWindowParts, limitTone } from '$lib/features/accounts/format'
  import {
    accountSubtitle,
    foreignBlockers,
    isAccount,
    isConfigured,
    isReady,
    isSignedInAccount,
    providerLabel,
    providerStatus,
    sourceDetail
  } from '$lib/features/accounts/providers'
  import { formatTokens } from '$lib/features/chat/format'
  import Icon from '$lib/icons/Icon.svelte'
  import type {
    AxoAccountUsage,
    AxoModelRuleList,
    AxoModelRuleOp,
    AxoModelRuleSide,
    AxoProvider,
    AxoProviderModel
  } from '$lib/types/backend'
  import { RefreshIcon } from '@hugeicons/core-free-icons'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import ModelRuleEditor from './ModelRuleEditor.svelte'
  import ProviderIdentity from './ProviderIdentity.svelte'

  let {
    host,
    provider,
    usage,
    warnAt,
    nowMs,
    refreshingUsage,
    refreshError,
    models,
    modelsLoading,
    modelsCurrent,
    initialQuery = '',
    roles,
    providerRules,
    disabled,
    relisting,
    onTick,
    onTickMany,
    onRelist,
    onRefreshUsage,
    onEditRule,
    actions
  }: {
    host: string | null
    provider: AxoProvider
    usage: AxoAccountUsage | undefined
    warnAt: number | null
    nowMs: number
    refreshingUsage: boolean
    refreshError: string | null
    /** Every model, blocked or not; undefined until loaded. */
    models: AxoProviderModel[] | undefined
    modelsLoading: boolean
    /** Whether `models` is the latest read; cached rows are display-only while refreshing or after a failed read. */
    modelsCurrent: boolean
    /** Optional initial model filter (for example when opened from a model search match). */
    initialQuery?: string
    /** Role names by model selector, without effort or tier. */
    roles: ReadonlyMap<string, string[]>
    /** This provider's own regex rules. */
    providerRules: AxoModelRuleList
    disabled: boolean
    relisting: boolean
    onTick: (target: string, enabled: boolean) => Promise<void>
    onTickMany: (targets: string[], enabled: boolean) => Promise<void>
    onRelist: () => void
    onRefreshUsage: () => void
    /** Saves one rule edit; resolves to why it was rejected, or null once saved. */
    onEditRule: (side: AxoModelRuleSide, op: AxoModelRuleOp, pattern: string) => Promise<string | null>
    actions: Snippet<[AxoProvider]>
  } = $props()

  const name = $derived(providerLabel(provider))
  const configured = $derived(isConfigured(provider))
  const foreign = $derived(foreignBlockers(provider.blockedBy))
  const hint = $derived(sourceDetail(provider))
  const showUsage = $derived(isSignedInAccount(provider) && provider.supportsUsage)
  const limits = $derived(usage?.limits ?? [])
  const hitLimit = $derived(limits.find((limit) => limitTone(limit, warnAt) === 'danger'))

  const status = $derived.by((): { tone: StatusTone; label: string } => {
    if (provider.problem !== null) return { tone: 'danger', label: 'Needs attention' }
    if (showUsage && hitLimit) return { tone: 'waiting', label: 'Limit reached' }
    return providerStatus(provider)
  })

  const identityDetail = $derived(usage?.account ?? (configured ? null : accountSubtitle(provider.id)))
  const showId = $derived(provider.id !== provider.name)

  const note = $derived.by((): string | null => {
    if (configured || !isAccount(provider)) return null
    if (provider.actions.login)
      return 'Log In lets you choose how to sign in. Plan, usage limits and your account models appear once you are signed in.'
    if (provider.methods.external)
      return 'Signed in outside Axome. Sign in with the tool that manages this account and it appears here.'
    return 'Sign-in is not available for this account right now.'
  })

  const hasProviderRules = $derived(providerRules.allow.length > 0 || providerRules.block.length > 0)
  // Latched by any edit, so removing the last rule keeps the editor open.
  let showRulesEditor = $state(false)

  function editRule(side: AxoModelRuleSide, op: AxoModelRuleOp, pattern: string): Promise<string | null> {
    showRulesEditor = true
    return onEditRule(side, op, pattern)
  }

  // ProvidersView keys this page by provider, so the filter seeds once per provider.
  let filter = $state(untrack(() => initialQuery))

  const needle = $derived(filter.trim().toLowerCase())

  interface ModelRow {
    model: AxoProviderModel
    shown: boolean
    /** Why a tick cannot change this model; null when it can. */
    lock: string | null
  }

  /** The host's reason a tick cannot change this model, worded for its row. */
  function lockReason(model: AxoProviderModel): string | null {
    switch (model.lock) {
      case null:
        return null
      case 'foreign': {
        const blockers = foreignBlockers(model.blockedBy)
        return blockers.length > 0 ? `blocked by ${blockers.join(', ')}` : 'blocked by another policy'
      }
      case 'blocked':
        return 'blocked by rule'
      case 'excluded':
        return 'filtered by allow rule'
    }
  }

  // Ticks act on rows; until the latest read lands the rows (and their locks) may be stale.
  const ticksDisabled = $derived(disabled || !modelsCurrent)

  const rows = $derived.by((): ModelRow[] =>
    (models ?? [])
      .filter((model) => !needle || [model.name, model.id].some((text) => text.toLowerCase().includes(needle)))
      .map((model) => ({ model, shown: model.blockedBy.length === 0, lock: lockReason(model) }))
  )
  const rowsShown = $derived(rows.filter((row) => row.shown).length)

  /** Selectors of the editable rows a tick to `enabled` would change. */
  function changed(range: readonly ModelRow[], enabled: boolean): string[] {
    return range.filter((row) => row.lock === null && row.shown !== enabled).map((row) => row.model.selector)
  }
  const toShow = $derived(changed(rows, true))
  const toHide = $derived(changed(rows, false))

  function setAll(enabled: boolean) {
    if (ticksDisabled) return
    // Unfiltered, tick the provider itself so its future models follow.
    if (!needle) return void onTick(provider.id, enabled)
    void onTickMany(enabled ? toShow : toHide, enabled)
  }

  // The last clicked selector; Shift-click ticks the range to it when it is still listed.
  let anchor: string | null = null
  function clickModel(row: ModelRow, shift: boolean) {
    if (ticksDisabled || row.lock !== null) return
    const enabled = !row.shown
    const at = (selector: string | null) => rows.findIndex((other) => other.model.selector === selector)
    const from = shift ? at(anchor) : -1
    const to = at(row.model.selector)
    if (from >= 0 && to >= 0 && from !== to) {
      void onTickMany(changed(rows.slice(Math.min(from, to), Math.max(from, to) + 1), enabled), enabled)
    } else {
      void onTick(row.model.selector, enabled)
    }
    anchor = row.model.selector
  }

  const uid = $props.id()
</script>

<header class="flex flex-col gap-4 pb-8">
  <div class="flex items-start justify-between gap-4">
    <div class="flex min-w-0 flex-1 items-center gap-3">
      <span
        aria-hidden="true"
        class="grid size-8 shrink-0 place-items-center rounded-md border border-edge bg-raised font-mono text-md uppercase {isReady(
          provider
        )
          ? 'text-accent'
          : 'text-subtle'}"
      >
        {provider.name[0]}
      </span>
      <div class="flex min-w-0 flex-1 flex-col gap-0.5">
        <div class="flex items-center gap-2">
          <ProviderIdentity {provider} {usage} title={provider.id} class="truncate text-md" />
        </div>
        {#if showId || identityDetail}
          <span class="truncate text-xs text-muted"
            >{#if showId}<span class="font-mono">{provider.id}</span>{/if}{#if showId && identityDetail}
              ·
            {/if}{identityDetail ?? ''}</span
          >
        {/if}
      </div>
    </div>
    <div class="flex shrink-0 items-center gap-2 pt-1.5">
      <StatusDot tone={status.tone} label={status.label} />
      <span class="text-xs {provider.problem ? 'text-danger' : 'text-muted'}">{status.label}</span>
    </div>
  </div>

  {#if provider.actions.login || provider.actions.setKey || provider.actions.logout}
    <div class="flex flex-wrap items-center gap-2">
      {@render actions(provider)}
    </div>
  {/if}

  {#if provider.problem !== null}
    <Alert.Root variant="danger" class="flex flex-col gap-1.5">
      <p class="font-medium">Needs attention</p>
      <p class="text-xs">
        Axome could not prepare the saved credentials for {name}. Chats using its models may fail until this is
        resolved.
      </p>
      <p class="font-mono text-2xs opacity-80">{provider.problem}</p>
    </Alert.Root>
  {/if}
  {#if foreign.length > 0}
    <Alert.Root variant="warning">Blocked by {foreign.join(', ')}; it cannot be allowed here.</Alert.Root>
  {/if}
  {#if hint}
    <p class="font-mono text-xs text-subtle">{hint}</p>
  {/if}
  {#if note}
    <p class="text-xs text-muted">{note}</p>
  {/if}
</header>

{#if showUsage}
  <SettingsSection
    title="Usage"
    description="Limits update from new provider connections and refresh on demand at most every five minutes."
  >
    {#snippet actions()}
      <span class="text-xs text-subtle">{formatUpdatedAge(usage, nowMs) ?? 'Not updated yet'}</span>
      {#if provider.problem === null}
        <Button size="xs" disabled={refreshingUsage} onclick={onRefreshUsage}>
          {#if refreshingUsage}
            <Spinner size={11} />
          {:else}
            <Icon icon={RefreshIcon} size={12} />
          {/if}
          Refresh
        </Button>
      {/if}
    {/snippet}

    {#if provider.problem !== null}
      <p class="text-xs text-muted">Fix the credential problem above to check account usage.</p>
    {:else if limits.length > 0}
      <div class="flex flex-col divide-y divide-edge rounded-lg border border-edge bg-surface px-5">
        {#each limits as limit (limit.id)}
          <div class="py-3">
            <UsageLimitRow {limit} {warnAt} {nowMs} />
          </div>
        {/each}
      </div>
    {:else}
      <p class="text-xs text-muted">
        {refreshingUsage ? 'Checking account limits…' : 'No usage reported yet. Refresh to check for limits.'}
      </p>
    {/if}

    {#if hitLimit && provider.problem === null}
      {@const parts = formatWindowParts(hitLimit)}
      {@const reset = formatReset(hitLimit.resetsAt, nowMs)}
      <Alert.Root variant="warning" class="flex flex-col gap-1">
        <p class="font-medium">{parts.title} limit reached</p>
        <p class="text-xs">
          {hitLimit.model ?? name} requests may be limited{reset ? ` until ${reset.compact}` : ''}.
        </p>
      </Alert.Root>
    {/if}

    {#if refreshError}
      <Alert.Root variant="danger">{refreshError}</Alert.Root>
    {/if}
  </SettingsSection>
{/if}

<SettingsSection
  title="Regex Rules"
  description="Match model IDs on this provider without the provider prefix. Other providers are unaffected."
>
  {#if hasProviderRules || showRulesEditor}
    <ModelRuleEditor
      {host}
      rules={providerRules}
      provider={provider.id}
      corpus={models}
      total={models?.length ?? null}
      {disabled}
      onEdit={editRule}
    />
  {:else}
    <div class="flex items-center justify-between gap-4">
      <p class="text-sm text-muted">No regex rules configured for this provider.</p>
      <Button size="xs" {disabled} onclick={() => (showRulesEditor = true)}>Add Rules</Button>
    </div>
  {/if}
</SettingsSection>

<SettingsSection
  title="Models"
  description={provider.models > 0
    ? `${provider.shown} of ${provider.models} shown. Shift-click to tick or untick a range.`
    : undefined}
>
  {#snippet actions()}
    <Button size="xs" disabled={disabled || relisting} onclick={onRelist}>
      {#if relisting}<Spinner size={11} />{:else}<Icon icon={RefreshIcon} size={12} />{/if}
      Refresh Models
    </Button>
  {/snippet}

  {#if models === undefined}
    <p class="flex items-center gap-2 text-sm text-muted">
      {#if modelsLoading}<Spinner size={12} /> Loading models…{:else}Models not loaded.{/if}
    </p>
  {:else if models.length === 0}
    <p class="text-sm text-muted">No models known.</p>
  {:else}
    <div class="flex flex-col gap-3">
      <div class="flex items-center gap-2">
        <div class="flex-1">
          <SearchInput
            bind:value={filter}
            placeholder={`Filter ${models.length} models…`}
            aria-label={`Filter ${name} models`}
          />
        </div>
        {#if modelsLoading}<Spinner size={11} label="Refreshing models" class="shrink-0 text-muted" />{/if}
        <span class="shrink-0 font-mono text-xs text-muted">{rowsShown} / {rows.length}</span>
        <Button variant="text" size="xs" disabled={ticksDisabled || toShow.length === 0} onclick={() => setAll(true)}
          >{needle ? 'Show Matching' : 'Show All'}</Button
        >
        <Button variant="text" size="xs" disabled={ticksDisabled || toHide.length === 0} onclick={() => setAll(false)}
          >{needle ? 'Hide Matching' : 'Hide All'}</Button
        >
      </div>

      {#if rows.length > 0}
        <ul class="flex flex-col rounded-lg border border-edge bg-surface p-1.5">
          {#each rows as row, index (row.model.selector)}
            {@const { model, shown, lock } = row}
            {@const modelRoles = roles.get(model.selector) ?? []}
            {@const lockId = `${uid}-lock-${index}`}
            <li>
              <!-- Controlled: the box shows the server's state; a click only asks for the change. -->
              <button
                type="button"
                role="checkbox"
                aria-checked={shown}
                aria-label={`Use ${model.name}`}
                aria-describedby={lock === null ? undefined : lockId}
                disabled={ticksDisabled || lock !== null}
                class="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-sm bg-transparent px-2 text-left text-sm outline-none select-none hover:bg-raised focus-visible:shadow-focus-ring disabled:cursor-not-allowed disabled:opacity-60"
                onclick={(event) => clickModel(row, event.shiftKey)}
              >
                <CheckboxIndicator checked={shown} />
                <span class="min-w-0 truncate {shown ? 'text-fg' : 'text-muted'}" title={model.selector}>
                  {model.name}{#if model.name !== model.id}{' '}<span class="font-mono text-xs text-subtle"
                      >{model.id}</span
                    >{/if}
                </span>
                {#each modelRoles as role (role)}
                  <Chip tone="accent" class="font-mono text-xs">@{role}</Chip>
                {/each}
                <span id={lock === null ? undefined : lockId} class="ml-auto shrink-0 font-mono text-xs text-subtle">
                  {lock ?? formatTokens(model.contextWindow)}
                </span>
              </button>
            </li>
          {/each}
        </ul>
      {:else}
        <p class="py-2 text-sm text-muted">No models match “{filter.trim()}”.</p>
      {/if}
    </div>
  {/if}
</SettingsSection>
