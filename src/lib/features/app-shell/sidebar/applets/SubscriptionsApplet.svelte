<!--
  @component
  SubscriptionsApplet — rail-foot applet showing subscription usage limits for
  the active host (local or paired service). Renders nothing when hidden
  in settings or when no usage-capable account is signed in.
-->

<script lang="ts">
  import { untrack } from 'svelte'
  import RailApplet, { appletHeadingClass, type AppletSide } from './RailApplet.svelte'
  import { Button } from '$lib/components/ui/button'
  import { ProgressRing, Spinner } from '$lib/components/ui/progress'
  import UsageBar from '$lib/features/accounts/UsageBar.svelte'
  import {
    formatLimit,
    formatReset,
    formatUpdatedAge,
    formatWindowParts,
    limitTone,
    summarizeAccounts
  } from '$lib/features/accounts/format'
  import { providerLabel, providerLoginRequest, type LoginRequest } from '$lib/features/accounts/providers'
  import {
    getHostAccountsState,
    refreshHostUsage,
    reloadHostAccounts,
    watchHostAccounts
  } from '$lib/features/accounts/state.svelte'
  import { openSettingsPage } from '$lib/features/settings/dialog/actions'
  import { getDesktopSettings } from '$lib/features/settings/state/settings.svelte'
  import ProviderLoginDialog from '$lib/features/settings/views/ProviderLoginDialog.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoProvider } from '$lib/types/backend'
  import { hostRootKey } from '$lib/utils/location'
  import { UserAccountIcon } from '@hugeicons/core-free-icons'

  let {
    folderPath,
    side,
    anchor = null,
    open = $bindable(false)
  }: {
    folderPath: string | null
    side: AppletSide
    anchor?: HTMLElement | null
    open?: boolean
  } = $props()

  let loginRequest = $state<LoginRequest | null>(null)
  let nowMs = $state(Date.now())

  const host = $derived(hostRootKey(folderPath))
  const desktop = $derived(getDesktopSettings())
  const enabled = $derived(desktop?.window.showSubscriptionsApplet ?? true)
  const warnAt = $derived(desktop?.window.subscriptionsWarnAt ?? null)
  const accountsState = $derived(getHostAccountsState(host))
  const summary = $derived(summarizeAccounts(accountsState.providers, accountsState.usage, warnAt, nowMs))
  const leading = $derived(summary.accounts[0] ?? null)
  const ringTone = { normal: 'muted', warning: 'warning', danger: 'danger' } as const

  $effect(() => {
    if (!enabled) return
    return watchHostAccounts(host)
  })

  $effect(() => {
    if (!open || !enabled) return
    nowMs = Date.now()
    // Only opening refreshes; the request's own state changes must not rerun this.
    const target = host
    untrack(() => refreshHostUsage(target))
    const timer = setInterval(() => {
      nowMs = Date.now()
    }, 60_000)
    return () => clearInterval(timer)
  })

  function startLogin(provider: AxoProvider) {
    if (!provider.actions.login) return
    open = false
    loginRequest = providerLoginRequest(provider, null)
  }

  function openAccounts() {
    open = false
    openSettingsPage('providers')
  }
</script>

{#if enabled && leading}
  <RailApplet bind:open label="Subscriptions" status={summary.status} showStatusDot={false} {side} {anchor}>
    {#snippet icon()}
      {#if leading.needsAttention || leading.headline?.used === null}
        <Icon icon={UserAccountIcon} size={16} class={leading.needsAttention ? 'text-danger' : undefined} />
      {:else}
        <ProgressRing value={leading.headline?.used ?? 0} tone={ringTone[leading.tone]} size={16} />
      {/if}
    {/snippet}

    <div class="@container flex max-h-[min(32rem,55dvh)] flex-col gap-2 overflow-y-auto">
      {#each summary.accounts as account (account.provider.id)}
        {@const limits = account.usage?.limits ?? []}
        {@const refreshError = accountsState.refreshErrors[account.provider.id] ?? null}
        <section>
          <div class="flex items-baseline gap-1.5 {appletHeadingClass}">
            <span>{account.name}</span>
            {#if account.usage?.plan}
              <span class="font-mono text-2xs font-normal tracking-normal text-subtle normal-case">
                {account.usage.plan}
              </span>
            {/if}
          </div>

          {#if account.needsAttention}
            <p class="px-2 py-1 text-xs leading-relaxed text-muted">
              Needs attention: <span class="font-mono text-2xs">{account.provider.problem}</span>
            </p>
          {:else if limits.length > 0}
            <div class="flex flex-col">
              {#each limits as limit (limit.id)}
                {@const parts = formatWindowParts(limit)}
                {@const tone = limitTone(limit, warnAt)}
                {@const scope = limit.model && parts.scope}
                {@const label = scope ? `${parts.shortTitle} · ${scope}` : parts.shortTitle}
                {@const reset = formatReset(limit.resetsAt, nowMs)}
                {@const { countOnly, value, detail } = formatLimit(limit)}
                {@const annotation = detail ?? reset?.compact}
                <div
                  class="grid grid-cols-[minmax(0,1fr)_auto_auto] items-center gap-x-2 gap-y-1.5 px-2 py-1.5 text-sm @min-[26rem]:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(4ch,max-content)_10ch]"
                >
                  <span class="col-start-1 row-start-1 truncate text-fg" title={label}>
                    {parts.shortTitle}{#if scope}<span class="text-muted"> · {scope}</span>{/if}
                  </span>
                  {#if !countOnly}
                    <UsageBar
                      used={limit.used}
                      {tone}
                      class="col-span-full row-start-2 h-1 bg-edge @min-[26rem]:col-span-1 @min-[26rem]:col-start-2 @min-[26rem]:row-start-1"
                    />
                  {/if}
                  <span
                    class={[
                      'col-start-2 row-start-1 max-w-32 truncate text-right font-mono text-2xs',
                      countOnly ? '@min-[26rem]:col-end-4 @min-[26rem]:max-w-none' : '@min-[26rem]:col-start-3',
                      !annotation && '@max-[26rem]:col-end-4',
                      tone === 'danger' ? 'text-danger' : tone === 'warning' ? 'text-warning' : 'text-fg'
                    ]}
                    title={value}
                  >
                    {value}
                  </span>
                  {#if annotation}
                    <span
                      class="col-start-3 row-start-1 max-w-24 truncate text-right font-mono text-2xs text-subtle @min-[26rem]:col-start-4"
                      title={detail ?? reset?.full}
                    >
                      {annotation}
                    </span>
                  {/if}
                </div>
              {/each}
            </div>
          {:else if refreshError}
            <p class="px-2 py-1 text-xs text-danger">{refreshError}</p>
          {:else if accountsState.refreshing}
            <div class="flex items-center gap-2 px-2 py-1 text-xs text-muted">
              <Spinner size={11} />
              <span>Checking usage…</span>
            </div>
          {:else}
            <p class="px-2 py-1 text-xs text-subtle">No usage reported yet.</p>
          {/if}

          {#if refreshError && limits.length > 0}
            <p class="px-2 pt-1 text-2xs text-danger">{refreshError}</p>
          {/if}
        </section>
      {/each}

      {#each summary.signedOut as provider (provider.id)}
        <section>
          <div class={appletHeadingClass}>{providerLabel(provider)}</div>
          <div class="flex h-7 items-center gap-2 px-2 text-xs text-muted">
            <span>Not signed in</span>
            <Button variant="ghost" size="xs" class="ml-auto" onclick={() => startLogin(provider)}>Log In</Button>
          </div>
        </section>
      {/each}
    </div>

    {#snippet actions()}
      {#if leading.needsAttention}
        <Button variant="ghost" size="xs" onclick={openAccounts}>Accounts…</Button>
        {#if leading.provider.actions.login}
          <Button variant="accent" size="xs" onclick={() => startLogin(leading.provider)}>Log In</Button>
        {/if}
      {:else}
        <span class="mr-auto truncate text-2xs text-subtle">
          {formatUpdatedAge(leading.usage, nowMs) ?? 'Not updated yet'}
        </span>
        <Button variant="ghost" size="xs" disabled={accountsState.refreshing} onclick={() => refreshHostUsage(host)}>
          {#if accountsState.refreshing}<Spinner size={10} />{/if}
          Refresh
        </Button>
        <Button variant="default" size="xs" onclick={openAccounts}>Accounts…</Button>
      {/if}
    {/snippet}
  </RailApplet>
{/if}

<ProviderLoginDialog bind:request={loginRequest} {host} onDone={() => void reloadHostAccounts(host)} />
