<!--
  @component
  AccountsView — subscription accounts you sign in to (OAuth login, usage
  limits, and sidebar rail applet preferences).
-->

<script lang="ts">
  import { onMount } from 'svelte'
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { Select } from '$lib/components/ui/select'
  import { StatusDot, type StatusTone } from '$lib/components/ui/status-dot'
  import { Switch } from '$lib/components/ui/switch'
  import UsageBar from '$lib/features/accounts/UsageBar.svelte'
  import {
    accountDisplayName,
    accountSubtitle,
    formatLimit,
    formatReset,
    formatUpdatedAge,
    formatWindowParts,
    isExpiredAccount,
    isSignedInAccount,
    limitTone
  } from '$lib/features/accounts/format'
  import {
    getHostAccountsState,
    refreshHostUsage,
    reloadHostAccounts,
    watchHostAccounts
  } from '$lib/features/accounts/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoProvider, WindowSettings } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { RefreshIcon } from '@hugeicons/core-free-icons'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import { setSettingsPage } from '../dialog/state.svelte'
  import { getDesktopSettings, getSettingsHost, patchWindowSettings } from '../state/settings.svelte'
  import { sourceLabel } from './ProviderCredentials.svelte'
  import ProviderLoginDialog from './ProviderLoginDialog.svelte'

  const host = getSettingsHost()
  const accountsState = $derived(getHostAccountsState(host))
  const desktop = $derived(getDesktopSettings())
  const showApplet = $derived(desktop?.window.showSubscriptionsApplet ?? true)
  const warnAt = $derived(desktop?.window.subscriptionsWarnAt ?? null)

  let loginProvider = $state<string | null>(null)
  let busyProvider = $state<string | null>(null)
  let nowMs = $state(Date.now())

  const loginProviders = $derived(
    accountsState.providers
      .filter((provider) => provider.login)
      .sort((a, b) => accountDisplayName(a.id).localeCompare(accountDisplayName(b.id)))
  )
  const signedIn = $derived(loginProviders.filter(isSignedInAccount))
  const available = $derived(loginProviders.filter((provider) => !isSignedInAccount(provider)))

  const WARN_OPTIONS = [
    { value: '70', label: '70% of a window' },
    { value: '80', label: '80% of a window' },
    { value: '90', label: '90% of a window' },
    { value: 'off', label: 'Off' }
  ]

  onMount(() => {
    const stop = watchHostAccounts(host)
    void refreshHostUsage(host)
    const timer = setInterval(() => {
      nowMs = Date.now()
    }, 60_000)
    return () => {
      stop()
      clearInterval(timer)
    }
  })

  function cardStatus(provider: AxoProvider, hit: boolean): { tone: StatusTone; label: string } {
    if (isExpiredAccount(provider)) return { tone: 'danger', label: 'Needs attention' }
    if (hit) return { tone: 'waiting', label: 'Limit reached' }
    return { tone: 'success', label: 'Signed in' }
  }

  async function handleLogout(provider: AxoProvider) {
    if (busyProvider !== null) return
    busyProvider = provider.id
    try {
      const warning = await backend.axo.removeProvider(provider.id, null, host)
      if (warning !== null) notify.warning('Account logout warning', warning)
      await reloadHostAccounts(host)
    } catch (cause) {
      notify.error('Could not remove stored credentials', getErrorMessage(cause))
    } finally {
      busyProvider = null
    }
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
  badge: { text: string; accent?: boolean } | null,
  detail: string | null,
  status: { tone: StatusTone; label: string }
)}
  {@const name = accountDisplayName(provider.id)}
  <header class="flex items-center gap-3 px-4 py-3.5">
    <span
      aria-hidden="true"
      class="grid size-8 shrink-0 place-items-center rounded-md border border-edge bg-raised font-mono text-md uppercase {live
        ? 'text-accent'
        : 'text-subtle'}"
    >
      {name[0]}
    </span>
    <div class="flex min-w-0 flex-1 flex-col gap-0.5">
      <div class="flex items-center gap-2">
        <span class="truncate text-md font-semibold text-bright">{name}</span>
        {#if badge}
          <Badge variant={badge.accent ? 'accent' : 'default'}>{badge.text}</Badge>
        {/if}
      </div>
      <span class="truncate text-xs text-muted">
        <span class="font-mono">{provider.id}</span>{#if detail}
          · {detail}{/if}
      </span>
    </div>
    <div class="flex shrink-0 items-center gap-2">
      <StatusDot tone={status.tone} label={status.label} />
      <span class="text-xs text-muted">{status.label}</span>
    </div>
  </header>
{/snippet}

{#if accountsState.error}
  <div class="pb-4">
    <Alert.Root variant="danger">{accountsState.error}</Alert.Root>
  </div>
{/if}

{#if !accountsState.loaded}
  {#if !accountsState.error}
    <p class="flex items-center gap-2 text-sm text-muted"><Spinner /> Loading accounts…</p>
  {/if}
{:else}
  {#if signedIn.length > 0}
    <SettingsSection title="Signed in">
      <div class="flex flex-col gap-3">
        {#each signedIn as provider (provider.id)}
          {@const name = accountDisplayName(provider.id)}
          {@const expired = isExpiredAccount(provider)}
          {@const usage = accountsState.usage[provider.id]}
          {@const limits = usage?.limits ?? []}
          {@const hitLimit = limits.find((limit) => limitTone(limit, warnAt) === 'danger')}
          {@const status = cardStatus(provider, hitLimit !== undefined)}
          {@const refreshError = accountsState.refreshErrors[provider.id] ?? null}
          <article class="flex flex-col rounded-lg border border-edge bg-surface">
            {@render cardHeader(
              provider,
              true,
              usage?.plan ? { text: usage.plan, accent: true } : null,
              usage?.account ?? null,
              status
            )}

            <div class="flex flex-col gap-3 border-t border-edge px-4 py-3.5">
              {#if expired}
                <Alert.Root variant="danger" class="flex flex-col gap-2">
                  <p class="font-medium">Sign-in expired</p>
                  <p class="text-xs">
                    {name} refused the saved login. Chats using {name} models stop until you log in again; nothing else changes.
                  </p>
                  {#if provider.status.kind === 'error' && provider.status.message}
                    <p class="font-mono text-2xs opacity-80">{provider.status.message}</p>
                  {/if}
                  <div class="pt-1">
                    <Button
                      size="xs"
                      variant="accent"
                      disabled={busyProvider !== null || loginProvider !== null}
                      onclick={() => (loginProvider = provider.id)}
                    >
                      Log In
                    </Button>
                  </div>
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
                      {hitLimit.model ?? name} requests may be limited{reset
                        ? ` until ${reset.compact}`
                        : ''}.
                    </p>
                  </Alert.Root>
                {/if}

                {#if refreshError}
                  <Alert.Root variant="danger">{refreshError}</Alert.Root>
                {/if}
              {/if}
            </div>

            <footer class="flex items-center gap-3 border-t border-edge px-4 py-2 text-xs text-muted">
              {#if !expired && provider.supportsUsage}
                {@const age = formatUpdatedAge(usage, nowMs)}
                <span class="truncate">{age ?? 'Not updated yet'}</span>
                <Button
                  variant="text"
                  size="xs"
                  disabled={accountsState.refreshing}
                  onclick={() => void refreshHostUsage(host)}
                >
                  {#if accountsState.refreshing}
                    <Spinner size={11} />
                  {:else}
                    <Icon icon={RefreshIcon} size={12} />
                  {/if}
                  Refresh
                </Button>
              {:else if expired && usage}
                <span class="truncate">{formatUpdatedAge(usage, nowMs) ?? 'Not updated yet'}</span>
              {/if}
              <div class="ml-auto flex shrink-0 items-center gap-1.5">
                {#if !expired}
                  <Button size="xs" onclick={() => setSettingsPage('models')}>
                    {provider.models}
                    {provider.models === 1 ? 'model' : 'models'}
                  </Button>
                {/if}
                <Button
                  size="xs"
                  disabled={busyProvider !== null || loginProvider !== null}
                  onclick={() => void handleLogout(provider)}
                >
                  Log Out
                </Button>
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
          <article class="flex flex-col rounded-lg border border-edge bg-surface">
            {@render cardHeader(
              provider,
              false,
              existingSource ? { text: existingSource } : null,
              accountSubtitle(provider.id),
              {
                tone: existingSource ? 'success' : 'idle',
                label: existingSource ? 'Configured' : 'Not signed in'
              }
            )}

            <div class="border-t border-edge px-4 py-3 text-xs leading-relaxed text-muted">
              Log In opens your browser to authorize your subscription. Plan, usage limits and your account models
              appear here once you are signed in.
            </div>

            <footer class="flex items-center gap-3 border-t border-edge px-4 py-2 text-xs text-muted">
              {#if provider.models > 0}
                <span>{provider.models} {provider.models === 1 ? 'model' : 'models'} known offline</span>
              {/if}
              <div class="ml-auto flex shrink-0 items-center gap-1.5">
                {#if provider.source.kind === 'apiKey'}
                  <Button
                    size="xs"
                    disabled={busyProvider !== null || loginProvider !== null}
                    onclick={() => void handleLogout(provider)}
                  >
                    Remove
                  </Button>
                {/if}
                <Button
                  size="xs"
                  variant="accent"
                  disabled={busyProvider !== null || loginProvider !== null}
                  onclick={() => (loginProvider = provider.id)}
                >
                  Log In
                </Button>
              </div>
            </footer>
          </article>
        {/each}
      </div>
    </SettingsSection>
  {/if}

  {#if loginProviders.length === 0}
    <p class="py-6 text-sm text-muted">No sign-in accounts are registered on this host.</p>
  {/if}
{/if}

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

<ProviderLoginDialog
  bind:provider={loginProvider}
  {host}
  scopeFolder={null}
  disabled={busyProvider !== null}
  onDone={() => void reloadHostAccounts(host)}
/>
