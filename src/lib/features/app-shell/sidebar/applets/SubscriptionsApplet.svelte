<!--
  @component
  SubscriptionsApplet — rail-foot applet showing subscription usage limits for
  the active host (local desktop or remote server). Renders nothing when hidden
  in settings or when no usage-capable account is signed in.
-->

<script lang="ts">
  import RailApplet, { appletHeadingClass, type AppletSide } from './RailApplet.svelte'
  import { Button } from '$lib/components/ui/button'
  import { ProgressRing, Spinner } from '$lib/components/ui/progress'
  import UsageBar from '$lib/features/accounts/UsageBar.svelte'
  import {
    accountDisplayName,
    formatLimit,
    formatReset,
    formatUpdatedAge,
    formatWindowParts,
    limitTone,
    summarizeAccounts
  } from '$lib/features/accounts/format'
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
  import { hostRoot } from '$lib/utils/paths'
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

  let loginProvider = $state<string | null>(null)
  let nowMs = $state(Date.now())

  const host = $derived(hostRoot(folderPath))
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
    void refreshHostUsage(host)
    const timer = setInterval(() => {
      nowMs = Date.now()
    }, 60_000)
    return () => clearInterval(timer)
  })

  function startLogin(providerId: string) {
    open = false
    loginProvider = providerId
  }

  function openAccounts() {
    open = false
    openSettingsPage('accounts')
  }
</script>

{#if enabled && leading}
  <RailApplet bind:open label="Subscriptions" status={summary.status} {side} {anchor}>
    {#snippet icon()}
      {#if leading.headline?.used === null}
        <Icon icon={UserAccountIcon} size={16} />
      {:else}
        <ProgressRing value={leading.headline?.used ?? 0} tone={ringTone[leading.tone]} size={16} />
      {/if}
    {/snippet}

    <div class="flex max-h-96 flex-col gap-2 overflow-y-auto">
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

          {#if account.expired}
            <p class="px-2 py-1 text-xs leading-relaxed text-muted">
              {account.name} refused the saved login. Chats using {account.name} models pause until you log in again.
            </p>
          {:else if limits.length > 0}
            <div class="flex flex-col">
              {#each limits as limit (limit.id)}
                {@const parts = formatWindowParts(limit)}
                {@const tone = limitTone(limit, warnAt)}
                {@const isHeadline = account.headline?.id === limit.id}
                {@const reset = formatReset(limit.resetsAt, nowMs)}
                {@const { countOnly, value, detail } = formatLimit(limit)}
                <div
                  class="grid h-7 grid-cols-[minmax(0,1fr)_minmax(1.75rem,3.25rem)_auto_auto] items-center gap-1.5 rounded-sm px-2 text-xs {isHeadline
                    ? 'bg-surface'
                    : ''}"
                >
                  <span class="truncate text-fg" title={parts.compact}>{parts.compact}</span>
                  {#if !countOnly}<UsageBar used={limit.used} {tone} class="h-1 bg-edge" />{/if}
                  <span
                    class:col-span-2={countOnly}
                    class:truncate={countOnly}
                    class="text-right font-mono text-2xs {tone === 'danger'
                      ? 'text-danger'
                      : tone === 'warning'
                        ? 'text-warning'
                        : 'text-fg'}"
                    title={countOnly ? value : undefined}
                  >
                    {value}
                  </span>
                  <span class="truncate text-right font-mono text-2xs text-subtle">
                    {detail ?? reset?.compact ?? ''}
                  </span>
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
          <div class={appletHeadingClass}>{accountDisplayName(provider.id)}</div>
          <div class="flex h-7 items-center gap-2 px-2 text-xs text-muted">
            <span>Not signed in</span>
            <Button variant="ghost" size="xs" class="ml-auto" onclick={() => startLogin(provider.id)}>Log In</Button>
          </div>
        </section>
      {/each}
    </div>

    {#snippet actions()}
      {#if leading.expired}
        <Button variant="ghost" size="xs" onclick={openAccounts}>Accounts…</Button>
        <Button variant="accent" size="xs" onclick={() => startLogin(leading.provider.id)}>Log In</Button>
      {:else}
        <span class="mr-auto truncate text-2xs text-subtle">
          {#if summary.accounts.length > 1}
            Worst first
          {:else}
            {formatUpdatedAge(leading.usage, nowMs) ?? 'Not updated yet'}
          {/if}
        </span>
        <Button
          variant="ghost"
          size="xs"
          disabled={accountsState.refreshing}
          onclick={() => void refreshHostUsage(host)}
        >
          {#if accountsState.refreshing}<Spinner size={10} />{/if}
          Refresh
        </Button>
        <Button variant="default" size="xs" onclick={openAccounts}>Accounts…</Button>
      {/if}
    {/snippet}
  </RailApplet>
{/if}

<ProviderLoginDialog
  bind:provider={loginProvider}
  {host}
  scopeFolder={null}
  onDone={() => void reloadHostAccounts(host)}
/>
