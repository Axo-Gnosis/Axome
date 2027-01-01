<!--
  @component
  SubscriptionsApplet — rail-foot applet showing subscription usage limits for
  the active host (local or paired service). Renders nothing when hidden
  in settings or when no usage-capable account is signed in.
-->

<script lang="ts">
  import { untrack } from 'svelte'
  import RailApplet, { appletHeadingClass, type AppletSide } from './RailApplet.svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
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
  import { providerLoginRequest, type LoginRequest } from '$lib/features/accounts/providers'
  import {
    getHostAccountsState,
    refreshHostUsage,
    reloadHostAccounts,
    watchHostAccounts
  } from '$lib/features/accounts/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { openSettingsPage } from '$lib/features/settings/dialog/actions'
  import { getDesktopSettings, patchWindowSettings } from '$lib/features/settings/state/settings.svelte'
  import ProviderLoginDialog from '$lib/features/settings/views/ProviderLoginDialog.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoProvider, PinnedUsageLimit } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf, hostRootKey } from '$lib/utils/location'
  import { cn } from '$lib/utils/cn'
  import { PinIcon, UserAccountIcon } from '@hugeicons/core-free-icons'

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
  const hostKey = $derived(hostOf(folderPath) ?? '')
  const desktop = $derived(getDesktopSettings())
  const enabled = $derived(desktop?.window.showSubscriptionsApplet ?? true)
  const warnAt = $derived(desktop?.window.subscriptionsWarnAt ?? null)
  const pinnedLimit = $derived(desktop?.window.subscriptionsPinnedLimits?.[hostKey] ?? null)
  const accountsState = $derived(getHostAccountsState(host))
  const summary = $derived(summarizeAccounts(accountsState.providers, accountsState.usage, warnAt, nowMs, pinnedLimit))
  const tracked = $derived(summary.tracked)
  const otherAttention = $derived(
    summary.attention !== null && summary.attention.provider.id !== tracked?.account.provider.id
  )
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

  async function togglePin(providerId: string, limitId: string) {
    if (!desktop) return
    const current = { ...(desktop.window.subscriptionsPinnedLimits ?? {}) }
    const existing = current[hostKey]
    const next: Record<string, PinnedUsageLimit> = { ...current }
    if (existing?.providerId === providerId && existing.limitId === limitId) {
      delete next[hostKey]
    } else {
      next[hostKey] = { providerId, limitId }
    }
    try {
      await patchWindowSettings({ subscriptionsPinnedLimits: next })
    } catch (error) {
      notify.error('Update pinned limit failed', getErrorMessage(error))
    }
  }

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

{#if enabled && tracked}
  <RailApplet
    bind:open
    label="Subscriptions"
    status={summary.status}
    showStatusDot={false}
    dotTone={otherAttention ? 'danger' : null}
    {side}
    {anchor}
  >
    {#snippet icon()}
      {#if tracked.account.needsAttention || tracked.limit === null || tracked.limit.used === null || tracked.limit.spend !== null}
        <Icon icon={UserAccountIcon} size={16} class={tracked.account.needsAttention ? 'text-danger' : undefined} />
      {:else}
        <ProgressRing value={tracked.limit.used} tone={ringTone[tracked.tone]} size={16} />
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
            <div class="flex items-start justify-between gap-2 px-2 py-1">
              <p class="text-xs leading-relaxed text-muted">
                Needs attention: <span class="font-mono text-2xs">{account.provider.problem}</span>
              </p>
              {#if account.provider.actions.login}
                <Button variant="ghost" size="xs" onclick={() => startLogin(account.provider)}>Log In</Button>
              {/if}
            </div>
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
                {@const isPinned = pinnedLimit?.providerId === account.provider.id && pinnedLimit.limitId === limit.id}
                <div
                  class="group grid grid-cols-[minmax(0,1fr)_auto_auto_auto] items-center gap-x-2 gap-y-1.5 px-2 py-1.5 text-sm @min-[26rem]:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(4ch,max-content)_10ch_auto]"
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
                  <IconButton
                    size="sm"
                    tooltip={isPinned ? `Unpin ${account.name} ${parts.inline}` : `Pin ${account.name} ${parts.inline}`}
                    active={isPinned}
                    disabled={!desktop}
                    class={cn(
                      'col-start-4 row-start-1 @min-[26rem]:col-start-5',
                      isPinned
                        ? 'bg-accent-bg text-accent hover:bg-accent-bg hover:text-accent-bright'
                        : 'opacity-0 group-hover:opacity-100 focus-visible:opacity-100 touch:opacity-100'
                    )}
                    onclick={() => void togglePin(account.provider.id, limit.id)}
                  >
                    <Icon icon={PinIcon} size={12} />
                  </IconButton>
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
    </div>

    {#snippet actions()}
      {#if tracked.account.needsAttention}
        <Button variant="ghost" size="xs" onclick={openAccounts}>Accounts…</Button>
        {#if tracked.account.provider.actions.login}
          <Button variant="accent" size="xs" onclick={() => startLogin(tracked.account.provider)}>Log In</Button>
        {/if}
      {:else}
        <span class="mr-auto truncate text-2xs text-subtle">
          {formatUpdatedAge(tracked.account.usage, nowMs) ?? 'Not updated yet'}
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
