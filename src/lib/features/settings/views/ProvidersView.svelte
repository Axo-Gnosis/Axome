<!--
  @component
  ProvidersView — top-level overview and drill-down router for Settings → Providers.
  At the top level: a compact Usage strip for signed-in subscription accounts, a clean
  one-line provider list (clicking any row opens ProviderDetail), then Model Availability,
  the pi bridge, and the Sidebar rail applet settings.
-->

<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Badge } from '$lib/components/ui/badge'
  import { Button, iconButtonVariants } from '$lib/components/ui/button'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { SearchInput } from '$lib/components/ui/input'
  import { Spinner } from '$lib/components/ui/progress'
  import { Select } from '$lib/components/ui/select'
  import { Switch } from '$lib/components/ui/switch'
  import UsageLimitRow from '$lib/features/accounts/UsageLimitRow.svelte'
  import { formatUpdatedAge, limitTone } from '$lib/features/accounts/format'
  import { compareProviders, isConfigured, isSignedInAccount, providerLabel } from '$lib/features/accounts/providers'
  import { providerRuleCount } from '$lib/features/accounts/policyRules'
  import {
    getHostAccountsState,
    refreshHostUsage,
    reloadHostAccounts,
    watchHostAccounts
  } from '$lib/features/accounts/state.svelte'
  import { splitSelector } from '$lib/features/chat/elements/model-picker/selector'
  import { notify } from '$lib/features/notifications/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform } from '$lib/platform'
  import type {
    AxoModelRuleOp,
    AxoModelRuleSide,
    AxoProvider,
    AxoProviderModel,
    WindowSettings
  } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { ArrowRight01Icon, MoreHorizontalIcon, RefreshIcon } from '@hugeicons/core-free-icons'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import { closeProviderDetail, getProviderDetail, setProviderDetail } from '../dialog/state.svelte'
  import { getDesktopSettings, getSettingsHost, patchWindowSettings } from '../state/settings.svelte'
  import AddProviderDialog from './AddProviderDialog.svelte'
  import { createAxoFields } from './axoFields.svelte'
  import ModelRuleEditor from './ModelRuleEditor.svelte'
  import PiSection from './PiSection.svelte'
  import ProviderCredentials from './ProviderCredentials.svelte'
  import ProviderDetail from './ProviderDetail.svelte'
  import ProviderRow from './ProviderRow.svelte'

  const host = getSettingsHost()
  const fields = createAxoFields()
  const accountsState = $derived(getHostAccountsState(host))
  const desktop = $derived(getDesktopSettings())
  const showApplet = $derived(desktop?.window.showSubscriptionsApplet ?? true)
  const warnAt = $derived(desktop?.window.subscriptionsWarnAt ?? null)
  const detailTarget = $derived(getProviderDetail())

  let nowMs = $state(Date.now())
  let query = $state('')
  let busy = $state(false)
  let error = $state<string | null>(null)
  let relisting = $state<string | null>(null)
  let refreshingAll = $state(false)
  let adding = $state(false)
  // Rows of the configured providers plus any other provider opened here, from the latest
  // successful read. Kept while a newer read runs or after one fails, for display only.
  let models = $state.raw<Record<string, AxoProviderModel[]>>({})
  let modelsLoading = $state(false)
  let modelsError = $state<string | null>(null)
  // Providers opened that are not configured; reads keep including them while they exist.
  let requested = $state.raw<ReadonlySet<string>>(new Set())
  // Bumped to read again after a failure when nothing else changed.
  let modelsRetry = $state(0)
  const modelsCurrent = $derived(!modelsLoading && modelsError === null)
  // Latched by any edit, so removing the last global rule keeps the editor open.
  let showGlobalRules = $state(false)

  const all = $derived([...accountsState.providers].sort(compareProviders))
  const detailProvider = $derived(
    detailTarget ? (all.find((provider) => provider.id === detailTarget.id) ?? null) : null
  )
  const setUp = $derived(all.filter(isConfigured))
  const setUpIds = $derived(setUp.map((provider) => provider.id))
  // What global rule previews count over: every model of the configured providers.
  const configuredModelCount = $derived(
    setUp.every((provider) => provider.id in models)
      ? setUp.reduce((sum, provider) => sum + models[provider.id].length, 0)
      : null
  )
  const hasGlobalRules = $derived(
    accountsState.policyRules.allow.length > 0 || accountsState.policyRules.block.length > 0
  )
  const modelTotal = $derived(setUp.reduce((sum, provider) => sum + provider.models, 0))
  const modelShown = $derived(setUp.reduce((sum, provider) => sum + provider.shown, 0))
  const usageAccounts = $derived(all.filter((provider) => isSignedInAccount(provider) && provider.supportsUsage))
  const latestUsage = $derived.by(() => {
    let newest = undefined as (typeof accountsState.usage)[string] | undefined
    let newestAt = 0
    for (const provider of usageAccounts) {
      const report = accountsState.usage[provider.id]
      const at = Math.max(report?.fetchedAt ?? 0, report?.observedAt ?? 0)
      if (at > newestAt) {
        newest = report
        newestAt = at
      }
    }
    return newest
  })

  const needle = $derived(query.trim().toLowerCase())
  /** Returns whether the provider itself matched, or how many loaded models matched. */
  function matchProvider(provider: AxoProvider): { kind: 'provider' } | { kind: 'models'; count: number } | null {
    if (!needle) return { kind: 'provider' }
    const texts = [provider.name, provider.id, provider.via ?? '', ...(provider.methods.key?.env ?? [])]
    if (texts.some((text) => text.toLowerCase().includes(needle))) return { kind: 'provider' }
    const loaded = models[provider.id] ?? []
    const count = loaded.filter((model) =>
      [model.name, model.id].some((text) => text.toLowerCase().includes(needle))
    ).length
    return count > 0 ? { kind: 'models', count } : null
  }
  const matches = $derived(all.filter((provider) => matchProvider(provider) !== null))
  const configured = $derived(matches.filter(isConfigured))
  // Providers not set up show only while searching, a page at a time; Add Provider lists all.
  const UNCONFIGURED_PAGE = 20
  const unconfigured = $derived(needle ? matches.filter((provider) => !isConfigured(provider)) : [])
  const notSetUp = $derived(all.filter((provider) => !isConfigured(provider)))
  // pi account ids carry a `pi-` prefix; pi's sign-in options use its bare ids.
  const piSignedIn = $derived(
    new Set(
      all
        .filter((provider) => provider.via === 'pi' && isSignedInAccount(provider))
        .map((p) => p.id.replace(/^pi-/, ''))
    )
  )

  // Role names by the model each points at, without effort or tier. Unset roles use
  // @default, which already shows on that model.
  const roles = $derived.by(() => {
    const settings = fields.settings
    const byModel = new Map<string, string[]>()
    // Every loaded row, blocked or not, so an id containing `:` matches whole as in axo.
    const known = Object.values(models).flat()
    const entries: [string, string | null | undefined][] = [
      ['default', settings?.defaultModel],
      ...Object.entries(settings?.modelRoles ?? {})
    ]
    for (const [name, selector] of entries) {
      const model = selector ? splitSelector(selector, known)?.model : undefined
      if (!model || model.startsWith('@')) continue
      byModel.set(model, [...(byModel.get(model) ?? []), name])
    }
    return byModel
  })

  // One batch per provider read (credentials, policy and registry changes all cause one), per
  // newly opened provider, or per retry. A newer batch, or leaving, drops an older one's result.
  $effect(() => {
    const wanted = requested
    void modelsRetry
    const ids = accountsState.providers.filter((p) => isConfigured(p) || wanted.has(p.id)).map((p) => p.id)
    if (ids.length === 0) {
      models = {}
      modelsLoading = false
      modelsError = null
      return
    }
    let live = true
    modelsLoading = true
    backend.axo
      .providerModels(ids, host)
      .then(
        (result) => {
          if (!live) return
          models = Object.fromEntries(ids.map((id) => [id, result[id] ?? []]))
          modelsError = null
        },
        (cause: unknown) => {
          if (live) modelsError = getErrorMessage(cause)
        }
      )
      .finally(() => {
        if (live) modelsLoading = false
      })
    return () => {
      live = false
    }
  })

  // Opening a provider outside the configured batch (here, a search hit or a link from
  // elsewhere) adds it to later batches; going back reads nothing.
  $effect(() => {
    const id = detailTarget?.id
    if (!id) return
    untrack(() => {
      const provider = all.find((p) => p.id === id)
      if ((provider && isConfigured(provider)) || requested.has(id)) return
      requested = new Set([...requested, id])
    })
  })

  function openDetail(provider: AxoProvider, initialQuery = '') {
    setProviderDetail({
      id: provider.id,
      label: providerLabel(provider),
      initialQuery: initialQuery || undefined
    })
    // Reopening after a failed read tries again, even over cached rows.
    if (modelsError !== null) modelsRetry++
  }

  async function run(action: () => Promise<unknown>): Promise<void> {
    busy = true
    error = null
    try {
      await action()
    } catch (cause) {
      error = getErrorMessage(cause)
    } finally {
      busy = false
    }
  }

  function tick(target: string, enabled: boolean): Promise<void> {
    return run(() => backend.axo.setModelPolicy(target, enabled, host))
  }

  /** Several ticks as one busy period; stops at the first failure. */
  function tickMany(targets: string[], enabled: boolean): Promise<void> {
    if (targets.length === 0) return Promise.resolve()
    return run(async () => {
      for (const target of targets) await backend.axo.setModelPolicy(target, enabled, host)
    })
  }

  /** Saves one rule edit; resolves to why it failed, or null once saved and applied. */
  async function editRule(
    provider: string | null,
    side: AxoModelRuleSide,
    op: AxoModelRuleOp,
    pattern: string
  ): Promise<string | null> {
    try {
      await backend.axo.editModelPolicy(provider, side, op, pattern, host)
      return null
    } catch (cause) {
      return getErrorMessage(cause)
    } finally {
      // Saved or rejected: show what the host now has.
      void reloadHostAccounts(host)
    }
  }

  async function relist(provider: AxoProvider) {
    relisting = provider.id
    try {
      await run(async () => {
        await backend.axo.relistProvider(provider.id, host)
        await reloadHostAccounts(host)
      })
    } finally {
      relisting = null
    }
  }

  const WARN_OPTIONS = [
    { value: '70', label: '70% of a window' },
    { value: '80', label: '80% of a window' },
    { value: '90', label: '90% of a window' },
    { value: 'off', label: 'Off' }
  ]

  onMount(() => {
    const stop = watchHostAccounts(host)
    // Opening checks every healthy account; before the first load this waits for it.
    refreshHostUsage(host)
    const timer = setInterval(() => {
      nowMs = Date.now()
    }, 60_000)
    return () => {
      stop()
      clearInterval(timer)
    }
  })

  function saveWindowSettings(patch: Partial<WindowSettings>): void {
    void patchWindowSettings(patch).catch((cause) =>
      notify.error('Failed to save sidebar rail settings', getErrorMessage(cause))
    )
  }
</script>

<ProviderCredentials
  {host}
  scopeFolder={null}
  disabled={busy || !accountsState.loaded}
  onChanged={() => void reloadHostAccounts(host)}
>
  {#snippet children(actions, credentials)}
    {#if accountsState.modelsFile?.error}
      <Alert.Root variant="danger" class="mb-4">models.jsonc: {accountsState.modelsFile.error}</Alert.Root>
    {/if}
    {#each new Set([error, accountsState.error, modelsError].filter(Boolean)) as message (message)}
      <Alert.Root variant="danger" class="mb-4">{message}</Alert.Root>
    {/each}
    {#if accountsState.refreshError}
      <Alert.Root variant="danger" class="mb-4">Could not refresh usage: {accountsState.refreshError}</Alert.Root>
    {/if}

    {#if detailTarget}
      {#if detailProvider}
        {#key detailProvider.id}
          <ProviderDetail
            {host}
            provider={detailProvider}
            usage={accountsState.usage[detailProvider.id]}
            {warnAt}
            {nowMs}
            refreshingUsage={accountsState.refreshing}
            refreshError={accountsState.refreshErrors[detailProvider.id] ?? null}
            models={models[detailProvider.id]}
            {modelsLoading}
            {modelsCurrent}
            initialQuery={detailTarget.initialQuery ?? ''}
            {roles}
            providerRules={accountsState.policyRules.providers[detailProvider.id] ?? { allow: [], block: [] }}
            disabled={busy}
            relisting={relisting === detailProvider.id}
            onTick={tick}
            onTickMany={tickMany}
            onRelist={() => void relist(detailProvider)}
            onRefreshUsage={() => refreshHostUsage(host)}
            onEditRule={(side, op, pattern) => editRule(detailProvider.id, side, op, pattern)}
            {actions}
          />
        {/key}
      {:else if !accountsState.loaded}
        <p class="flex items-center gap-2 text-sm text-muted"><Spinner /> Loading provider…</p>
      {:else}
        <p class="mb-3 text-sm text-muted">Provider is no longer available.</p>
        <Button class="self-start" size="sm" onclick={closeProviderDetail}>Back to Providers</Button>
      {/if}
    {:else}
      {#if usageAccounts.length > 0}
        <SettingsSection title="Usage">
          {#snippet actions()}
            <span class="text-xs text-subtle">{formatUpdatedAge(latestUsage, nowMs) ?? 'Not updated yet'}</span>
            <Button
              size="xs"
              disabled={accountsState.refreshing || usageAccounts.every((p) => p.problem !== null)}
              onclick={() => refreshHostUsage(host)}
            >
              {#if accountsState.refreshing}
                <Spinner size={11} />
              {:else}
                <Icon icon={RefreshIcon} size={12} />
              {/if}
              Refresh
            </Button>
          {/snippet}

          <div class="flex flex-col gap-2.5">
            {#each usageAccounts as provider (provider.id)}
              {@const usage = accountsState.usage[provider.id]}
              {@const limits = usage?.limits ?? []}
              {@const hitLimit = limits.find((limit) => limitTone(limit, warnAt) === 'danger')}
              {@const refreshError = accountsState.refreshErrors[provider.id] ?? null}
              <button
                type="button"
                class="flex w-full cursor-pointer flex-col rounded-lg border border-edge bg-surface px-5 text-left outline-none hover:bg-raised focus-visible:shadow-focus-ring"
                onclick={() => openDetail(provider)}
              >
                <div class="flex w-full items-center gap-2.5 py-3.5">
                  <span class="shrink-0 text-lg font-bold text-bright">{provider.name}</span>
                  {#if usage?.plan}
                    <Badge variant="accent">{usage.plan}</Badge>
                  {/if}
                  {#if usage?.account}
                    <span class="min-w-0 truncate font-mono text-xs text-subtle">{usage.account}</span>
                  {/if}
                  <span class="ml-auto flex shrink-0 items-center gap-2">
                    {#if provider.problem !== null}
                      <Badge variant="danger">Needs attention</Badge>
                    {:else if hitLimit}
                      <Badge variant="warning">Limit reached</Badge>
                    {/if}
                    <Icon icon={ArrowRight01Icon} size={13} class="text-subtle" />
                  </span>
                </div>

                {#if provider.problem !== null}
                  <p class="truncate pb-3.5 font-mono text-xs text-danger">{provider.problem}</p>
                {:else if limits.length > 0}
                  <div class="flex flex-col divide-y divide-edge border-t border-edge">
                    {#each limits as limit (limit.id)}
                      <div class="py-3">
                        <UsageLimitRow {limit} {warnAt} {nowMs} trackClass="bg-edge" />
                      </div>
                    {/each}
                  </div>
                {:else if refreshError}
                  <p class="pb-3.5 text-xs text-danger">{refreshError}</p>
                {:else}
                  <p class="pb-3.5 text-xs text-subtle">
                    {accountsState.refreshing ? 'Checking account limits…' : 'No usage reported yet.'}
                  </p>
                {/if}

                {#if refreshError && limits.length > 0}
                  <p class="pb-3.5 text-xs text-danger">{refreshError}</p>
                {/if}
              </button>
            {/each}
          </div>
        </SettingsSection>
      {/if}

      <SettingsSection title="Providers">
        <div class="flex flex-col gap-3">
          <div class="flex items-center gap-2">
            <div class="flex-1">
              <SearchInput
                bind:value={query}
                placeholder="Search providers and models…"
                aria-label="Search providers"
              />
            </div>
            <Button variant="accent" size="sm" disabled={credentials.active} onclick={() => (adding = true)}>
              Add Provider
            </Button>
            <DropdownMenu.Root>
              <DropdownMenu.Trigger class={iconButtonVariants({ size: 'md' })} aria-label="More provider actions">
                {#if refreshingAll}<Spinner size={12} />{:else}<Icon icon={MoreHorizontalIcon} size={14} />{/if}
              </DropdownMenu.Trigger>
              <DropdownMenu.Content align="end" class="w-72">
                {#if platform.native && host === null}
                  <DropdownMenu.Item
                    disabled={busy}
                    onSelect={() => run(() => platform.native!.settings.openModelsFile())}
                    >Open models.jsonc</DropdownMenu.Item
                  >
                {/if}
                <DropdownMenu.Item
                  disabled={busy || !accountsState.loaded}
                  onSelect={async () => {
                    refreshingAll = true
                    await run(async () => {
                      await backend.axo.refreshModels(host)
                      await reloadHostAccounts(host)
                    })
                    refreshingAll = false
                  }}>Refresh Models</DropdownMenu.Item
                >
                <DropdownMenu.Separator />
                <p class="px-3 py-1.5 text-xs leading-relaxed text-subtle">
                  Built-in catalog plus custom providers from
                  <span class="font-mono break-all">{accountsState.modelsFile?.path ?? 'models.jsonc'}</span>.
                </p>
              </DropdownMenu.Content>
            </DropdownMenu.Root>
          </div>

          {#snippet list(providers: AxoProvider[])}
            <div class="flex flex-col divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-surface">
              {#each providers as provider (provider.id)}
                {@const found = matchProvider(provider)}
                {@const modelMatches = found?.kind === 'models' ? found.count : 0}
                <ProviderRow
                  {provider}
                  usage={accountsState.usage[provider.id]}
                  {roles}
                  matchingModels={modelMatches}
                  ruleCount={providerRuleCount(provider.id, accountsState.policyRules)}
                  disabled={busy}
                  onOpen={() => openDetail(provider, modelMatches > 0 ? query.trim() : '')}
                  onTick={tick}
                />
              {/each}
            </div>
          {/snippet}

          {#if !accountsState.loaded}
            {#if !accountsState.error}
              <p class="flex items-center gap-2 py-2 text-sm text-muted"><Spinner /> Loading providers…</p>
            {/if}
          {:else}
            {#if configured.length > 0}
              {@render list(configured)}
            {:else if !needle}
              <p class="py-4 text-sm text-muted">No providers set up yet. Add Provider signs in or adds a key.</p>
            {/if}
            {#if unconfigured.length > 0}
              <p class="pt-1 text-xs text-muted">Not set up · {unconfigured.length}</p>
              {@render list(unconfigured.slice(0, UNCONFIGURED_PAGE))}
              {#if unconfigured.length > UNCONFIGURED_PAGE}
                <p class="text-xs text-subtle">
                  {unconfigured.length - UNCONFIGURED_PAGE} more match. Narrow the search to see them.
                </p>
              {/if}
            {/if}
            {#if needle && matches.length === 0}
              <p class="py-4 text-center text-sm text-muted">No providers or models match “{query.trim()}”.</p>
            {/if}
            <p class="text-xs text-muted">
              {setUp.length}
              {setUp.length === 1 ? 'provider' : 'providers'} set up · {modelShown} of {modelTotal} models shown · {modelTotal -
                modelShown} blocked{#if !needle && notSetUp.length > 0}. Search also finds the {notSetUp.length} not set up.{/if}
            </p>
          {/if}
        </div>
      </SettingsSection>

      <SettingsSection
        title="Model Availability"
        description="Every model is shown unless you untick it or a rule hides it. An Allow rule shows only what it matches."
      >
        {#if hasGlobalRules || showGlobalRules}
          <div class="flex flex-col gap-3">
            <div class="flex flex-col gap-0.5">
              <h3 class="text-base font-medium text-bright">Global regex rules</h3>
              <p class="text-xs text-muted">
                Match <span class="font-mono">provider/model</span> across every provider. For one provider only, open that
                provider above.
              </p>
            </div>
            <ModelRuleEditor
              {host}
              rules={accountsState.policyRules}
              provider={null}
              providers={setUpIds}
              corpus={models}
              total={configuredModelCount}
              disabled={busy || !accountsState.loaded}
              onEdit={(side, op, pattern) => {
                showGlobalRules = true
                return editRule(null, side, op, pattern)
              }}
            />
          </div>
        {:else}
          <SettingRow
            as="div"
            label="Global regex rules"
            description="Match provider/model across every provider. Open a provider above for per-provider rules."
          >
            <Button size="xs" disabled={busy || !accountsState.loaded} onclick={() => (showGlobalRules = true)}>
              Add Rules
            </Button>
          </SettingRow>
        {/if}
      </SettingsSection>

      <PiSection {host} {fields} {accountsState} />

      <SettingsSection
        title="Sidebar rail"
        description={host ? 'These preferences apply to this desktop window.' : undefined}
      >
        <SettingRow
          label="Show the Subscriptions applet"
          description="A usage gauge at the foot of the sidebar rail, next to Nix and Notifications. Hidden when no usage-reporting account is signed in."
        >
          <Switch
            aria-label="Show the Subscriptions applet"
            checked={showApplet}
            disabled={!desktop}
            onCheckedChange={(checked) => saveWindowSettings({ showSubscriptionsApplet: checked })}
          />
        </SettingRow>

        <SettingRow label="Warn at" description="The applet gauge turns amber and gets a dot from this point.">
          <Select
            class="w-44 shrink-0"
            aria-label="Warn at"
            value={warnAt === null ? 'off' : String(warnAt)}
            disabled={!desktop || !showApplet}
            items={WARN_OPTIONS}
            onValueChange={(next) =>
              saveWindowSettings({
                subscriptionsWarnAt: next === 'off' ? null : Number(next)
              })}
          />
        </SettingRow>
      </SettingsSection>
    {/if}

    <AddProviderDialog
      open={adding}
      providers={notSetUp}
      {host}
      pi={accountsState.pi?.state === 'running'}
      piCredentials={accountsState.pi?.credentials ?? 'shared'}
      {piSignedIn}
      onPick={credentials.setUp}
      onPiChoose={credentials.login}
      onClose={() => (adding = false)}
    />
  {/snippet}
</ProviderCredentials>
