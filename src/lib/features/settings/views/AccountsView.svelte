<!--
  @component
  AccountsView — accounts you sign in to (logins and externally managed
  credentials), their usage limits, and sidebar rail applet preferences.
-->

<script lang="ts">
  import { onMount } from 'svelte'
  import * as Alert from '$lib/components/ui/alert'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { Select } from '$lib/components/ui/select'
  import { StatusDot, type StatusTone } from '$lib/components/ui/status-dot'
  import { Switch } from '$lib/components/ui/switch'
  import UsageBar from '$lib/features/accounts/UsageBar.svelte'
  import {
    formatLimit,
    formatReset,
    formatUpdatedAge,
    formatWindowParts,
    limitTone
  } from '$lib/features/accounts/format'
  import {
    accountSubtitle,
    compareProviders,
    credentialReminder,
    isAccount,
    isSignedInAccount,
    providerLabel,
    sourceDetail,
    sourceLabel,
    type LoginRequest
  } from '$lib/features/accounts/providers'
  import {
    getHostAccountsState,
    refreshHostUsage,
    reloadHostAccounts,
    watchHostAccounts
  } from '$lib/features/accounts/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoPiCredentials, AxoPiStatus, AxoProvider, WindowSettings } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { RefreshIcon } from '@hugeicons/core-free-icons'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import { setSettingsPage } from '../dialog/state.svelte'
  import { getDesktopSettings, getSettingsHost, patchWindowSettings } from '../state/settings.svelte'
  import AxoToggleRow from './AxoToggleRow.svelte'
  import { createAxoFields } from './axoFields.svelte'
  import PiSignInDialog from './PiSignInDialog.svelte'
  import ProviderCredentials from './ProviderCredentials.svelte'
  import ProviderIdentity from './ProviderIdentity.svelte'
  import ProviderLoginDialog from './ProviderLoginDialog.svelte'

  const host = getSettingsHost()
  const fields = createAxoFields()
  const accountsState = $derived(getHostAccountsState(host))
  const desktop = $derived(getDesktopSettings())
  const showApplet = $derived(desktop?.window.showSubscriptionsApplet ?? true)
  const warnAt = $derived(desktop?.window.subscriptionsWarnAt ?? null)

  let nowMs = $state(Date.now())

  const accounts = $derived(accountsState.providers.filter(isAccount).sort(compareProviders))
  const signedIn = $derived(accounts.filter(isSignedInAccount))
  const available = $derived(accounts.filter((provider) => !isSignedInAccount(provider)))
  const removable = $derived(accounts.some((provider) => provider.actions.logout))

  const piSettings = $derived(fields.settings?.pi)
  const pi = $derived(accountsState.pi)
  const piEnabled = $derived(piSettings?.enabled ?? pi?.enabled ?? true)
  const piRunning = $derived(pi?.state === 'running')
  const piAccounts = $derived(accountsState.providers.filter((provider) => provider.via === 'pi').length)
  // pi account ids carry a `pi-` prefix; the sign-in options use pi's bare ids.
  const piSignedIn = $derived(
    new Set(
      accountsState.providers
        .filter((provider) => provider.via === 'pi' && isSignedInAccount(provider))
        .map((provider) => provider.id.replace(/^pi-/, ''))
    )
  )
  let piPicking = $state(false)
  let piLogin = $state<LoginRequest | null>(null)

  const PI_CREDENTIALS: { value: AxoPiCredentials; label: string }[] = [
    { value: 'shared', label: 'Shared with pi' },
    { value: 'separate', label: 'Separate' }
  ]

  function piStatus(status: AxoPiStatus | null): { tone: StatusTone; label: string } {
    switch (status?.state) {
      case 'running':
        return { tone: 'success', label: `Running · ${piAccounts} ${piAccounts === 1 ? 'account' : 'accounts'}` }
      case 'starting':
        return { tone: 'working', label: 'Starting' }
      case 'failed':
        return { tone: 'danger', label: status.error ?? 'pi could not start' }
      default:
        return { tone: 'idle', label: 'Off' }
    }
  }

  // While pi starts, read again after each completed read; a start with no accounts
  // changes no registry, so no event would report it.
  $effect(() => {
    if (pi?.state !== 'starting') return
    const timer = setTimeout(() => void reloadHostAccounts(host), 1000)
    return () => clearTimeout(timer)
  })

  function saveCredentials(next: AxoPiCredentials) {
    piPicking = false
    fields.save(['pi', 'credentials'], next)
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

  function cardStatus(provider: AxoProvider, hit: boolean): { tone: StatusTone; label: string } {
    if (provider.problem !== null) return { tone: 'danger', label: 'Needs attention' }
    if (hit) return { tone: 'waiting', label: 'Limit reached' }
    return { tone: 'success', label: 'Signed in' }
  }

  function availableStatus(provider: AxoProvider): { tone: StatusTone; label: string } {
    if (provider.problem !== null) return { tone: 'danger', label: 'Needs attention' }
    if (provider.state === 'notNeeded') return { tone: 'success', label: 'No sign-in needed' }
    return { tone: 'idle', label: 'Not signed in' }
  }

  function availableGuidance(provider: AxoProvider): string {
    if (provider.state === 'notNeeded')
      return provider.methods.key?.optional
        ? 'Works without signing in; an API key is optional.'
        : 'Works without signing in.'
    if (provider.actions.login)
      return 'Log In lets you choose how to sign in. Plan, usage limits and your account models appear here once you are signed in.'
    if (provider.methods.external)
      return 'Signed in outside Axome. Sign in with the tool that manages this account and it appears here.'
    return 'Sign-in is not available for this account right now.'
  }

  function saveWindowSettings(patch: Partial<WindowSettings>): void {
    void patchWindowSettings(patch).catch((cause) =>
      notify.error('Failed to save sidebar rail settings', getErrorMessage(cause))
    )
  }
</script>

{#snippet cardHeader(
  provider: AxoProvider,
  live: boolean,
  tag: { text: string; accent?: boolean } | null,
  detail: string | null,
  status: { tone: StatusTone; label: string }
)}
  <header class="flex items-center gap-3 px-4 py-3.5">
    <ProviderIdentity {provider} {live} {detail}>
      {#snippet badge()}
        {#if tag}
          <Badge variant={tag.accent ? 'accent' : 'default'}>{tag.text}</Badge>
        {/if}
      {/snippet}
    </ProviderIdentity>
    <div class="flex shrink-0 items-center gap-2">
      <StatusDot tone={status.tone} label={status.label} />
      <span class="text-xs text-muted">{status.label}</span>
    </div>
  </header>
{/snippet}

{#if accountsState.error || accountsState.refreshError}
  <div class="flex flex-col gap-2 pb-4">
    {#if accountsState.error}<Alert.Root variant="danger">{accountsState.error}</Alert.Root>{/if}
    {#if accountsState.refreshError}
      <Alert.Root variant="danger">Could not refresh usage: {accountsState.refreshError}</Alert.Root>
    {/if}
  </div>
{/if}

<ProviderCredentials {host} scopeFolder={null} disabled={false} onChanged={() => void reloadHostAccounts(host)}>
  {#snippet children(actions)}
    {#if !accountsState.loaded}
      {#if !accountsState.error}
        <p class="flex items-center gap-2 text-sm text-muted"><Spinner /> Loading accounts…</p>
      {/if}
    {:else}
      {#if signedIn.length > 0}
        <SettingsSection title="Signed in">
          <div class="flex flex-col gap-3">
            {#each signedIn as provider (provider.id)}
              {@const name = providerLabel(provider)}
              {@const problem = provider.problem}
              {@const usage = accountsState.usage[provider.id]}
              {@const limits = usage?.limits ?? []}
              {@const hitLimit = limits.find((limit) => limitTone(limit, warnAt) === 'danger')}
              {@const status = cardStatus(provider, hitLimit !== undefined)}
              {@const refreshError = accountsState.refreshErrors[provider.id] ?? null}
              <!-- A stored login is what "Signed in" already says; name any other source. -->
              {@const source = provider.source?.kind === 'oauth' ? null : sourceLabel(provider)}
              {@const hint = sourceDetail(provider)}
              <article class="flex flex-col rounded-lg border border-edge bg-surface">
                {@render cardHeader(
                  provider,
                  true,
                  usage?.plan ? { text: usage.plan, accent: true } : source ? { text: source } : null,
                  usage?.account ?? null,
                  status
                )}

                <div class="flex flex-col gap-3 border-t border-edge px-4 py-3.5">
                  {#if hint}<p class="font-mono text-xs text-subtle">{hint}</p>{/if}
                  {#if problem !== null}
                    <Alert.Root variant="danger" class="flex flex-col gap-2">
                      <p class="font-medium">Needs attention</p>
                      <p class="text-xs">
                        Axome could not prepare the saved credentials for {name}. Chats using its models may fail until
                        this is resolved.
                      </p>
                      <p class="font-mono text-2xs opacity-80">{problem}</p>
                    </Alert.Root>
                  {:else}
                    {#if limits.length > 0}
                      <div class="flex flex-col gap-3">
                        {#each limits as limit (limit.id)}
                          {@const parts = formatWindowParts(limit)}
                          {@const tone = limitTone(limit, warnAt)}
                          {@const reset = formatReset(limit.resetsAt, nowMs)}
                          {@const { countOnly, value, detail } = formatLimit(limit)}
                          <div class="grid grid-cols-[9.5rem_minmax(0,1fr)_3.5rem_9.5rem] items-center gap-3 text-sm">
                            <div class="min-w-0">
                              <div class="truncate text-fg">{parts.title}</div>
                              {#if parts.scope}
                                <div class="truncate text-2xs text-subtle">{parts.scope}</div>
                              {/if}
                            </div>
                            {#if !countOnly}<UsageBar used={limit.used} {tone} />{/if}
                            <span
                              class:col-span-2={countOnly}
                              class:truncate={countOnly}
                              class="text-right font-mono text-xs {tone === 'danger'
                                ? 'text-danger-bright'
                                : tone === 'warning'
                                  ? 'text-warning-bright'
                                  : 'text-fg'}"
                              title={countOnly ? value : undefined}
                            >
                              {value}
                            </span>
                            <span class="truncate text-xs text-muted">
                              {detail ?? reset?.full ?? ''}
                            </span>
                          </div>
                        {/each}
                      </div>
                    {:else if provider.supportsUsage}
                      <p class="text-xs text-muted">
                        {accountsState.refreshing
                          ? 'Checking account limits…'
                          : 'No usage reported yet. Refresh to check for limits.'}
                      </p>
                    {:else}
                      <p class="text-xs text-muted">This account does not report usage limits.</p>
                    {/if}

                    {#if hitLimit}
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
                  {/if}
                </div>

                <footer class="flex items-center gap-3 border-t border-edge px-4 py-2 text-xs text-muted">
                  {#if problem === null && provider.supportsUsage}
                    {@const age = formatUpdatedAge(usage, nowMs)}
                    <span class="truncate">{age ?? 'Not updated yet'}</span>
                    <Button
                      variant="text"
                      size="xs"
                      disabled={accountsState.refreshing}
                      onclick={() => refreshHostUsage(host)}
                    >
                      {#if accountsState.refreshing}
                        <Spinner size={11} />
                      {:else}
                        <Icon icon={RefreshIcon} size={12} />
                      {/if}
                      Refresh
                    </Button>
                  {:else if problem !== null && usage}
                    <span class="truncate">{formatUpdatedAge(usage, nowMs) ?? 'Not updated yet'}</span>
                  {/if}
                  <div class="ml-auto flex shrink-0 items-center gap-1.5">
                    {#if problem === null}
                      <Button size="xs" onclick={() => setSettingsPage('models')}>
                        {provider.models}
                        {provider.models === 1 ? 'model' : 'models'}
                      </Button>
                    {/if}
                    {@render actions(provider)}
                  </div>
                </footer>
              </article>
            {/each}
          </div>
        </SettingsSection>
      {/if}

      {#if available.length > 0}
        <SettingsSection title="Available">
          <div class="flex flex-col gap-3">
            {#each available as provider (provider.id)}
              {@const existingSource = sourceLabel(provider)}
              {@const hint = sourceDetail(provider)}
              <article class="flex flex-col rounded-lg border border-edge bg-surface">
                {@render cardHeader(
                  provider,
                  false,
                  existingSource ? { text: existingSource } : null,
                  accountSubtitle(provider.id),
                  availableStatus(provider)
                )}

                <div class="flex flex-col gap-2 border-t border-edge px-4 py-3 text-xs leading-relaxed text-muted">
                  {#if provider.problem !== null}
                    <Alert.Root variant="danger" class="flex flex-col gap-1">
                      <p class="font-medium">Needs attention</p>
                      <p class="font-mono text-2xs opacity-80">{provider.problem}</p>
                    </Alert.Root>
                  {/if}
                  <p>{availableGuidance(provider)}</p>
                  {#if hint}<p class="font-mono text-subtle">{hint}</p>{/if}
                </div>

                <footer class="flex items-center gap-3 border-t border-edge px-4 py-2 text-xs text-muted">
                  {#if provider.models > 0}
                    <span>{provider.models} {provider.models === 1 ? 'model' : 'models'} known offline</span>
                  {/if}
                  <div class="ml-auto flex shrink-0 items-center gap-1.5">
                    {@render actions(provider)}
                  </div>
                </footer>
              </article>
            {/each}
          </div>
        </SettingsSection>
      {/if}

      {#if accounts.length === 0}
        <p class="py-6 text-sm text-muted">No sign-in accounts are registered on this host.</p>
      {:else if removable}
        <p class="pb-5 text-xs text-subtle">{credentialReminder}</p>
      {/if}
    {/if}
  {/snippet}
</ProviderCredentials>

<SettingsSection title="pi" description="Use the accounts pi signs in to, through pi's own library.">
  <AxoToggleRow
    {fields}
    path={['pi', 'enabled']}
    label="Use pi Accounts"
    description="Publish the accounts pi is signed in to. Needs Bun."
    checked={piEnabled}
  />
  <SettingRow
    label="Logins"
    description={piSettings?.credentials === 'separate'
      ? 'Separate: Axome keeps its own pi login files on the selected host. Switching restarts pi and copies no tokens.'
      : 'Shared: sign-in and sign-out also affect the pi installed on the selected host (PI_CODING_AGENT_DIR or ~/.pi/agent). Switching restarts pi and copies no tokens.'}
  >
    <Select
      class="w-44 shrink-0"
      aria-label="Logins"
      value={piSettings?.credentials ?? 'shared'}
      disabled={!fields.settings || !piEnabled}
      items={PI_CREDENTIALS}
      onValueChange={saveCredentials}
    />
  </SettingRow>
  <SettingRow label="Status" as="div">
    {#snippet description()}
      {@const status = piStatus(pi)}
      <span class="flex flex-col gap-1">
        <span class="flex items-center gap-2">
          <StatusDot tone={status.tone} label={status.label} />
          <span class={status.tone === 'danger' ? 'text-danger' : undefined}>{status.label}</span>
        </span>
        {#if piRunning && pi?.credentials === 'shared' && !pi.setUp}
          <span class="text-subtle">No pi logins on this machine yet.</span>
        {/if}
      </span>
    {/snippet}
    <Button size="xs" disabled={!piRunning} onclick={() => (piPicking = true)}>Add pi Account</Button>
  </SettingRow>
</SettingsSection>

<PiSignInDialog
  open={piPicking && piRunning}
  {host}
  credentials={pi?.credentials ?? 'shared'}
  signedIn={piSignedIn}
  onClose={() => (piPicking = false)}
  onChoose={(request) => (piLogin = request)}
/>
<ProviderLoginDialog bind:request={piLogin} {host} onDone={() => void reloadHostAccounts(host)} />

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
