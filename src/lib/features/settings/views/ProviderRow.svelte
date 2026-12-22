<!--
  @component
  ProviderRow — one compact line on the Providers page: a master tick for the
  whole provider, its name with plan/source badge, roles and account email, its
  status, shown/total model count, and a drill-down chevron to open ProviderDetail.
-->

<script lang="ts">
  import { Badge } from '$lib/components/ui/badge'
  import { Checkbox } from '$lib/components/ui/checkbox'
  import { Chip } from '$lib/components/ui/chip'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import {
    accountSubtitle,
    foreignBlockers,
    isConfigured,
    providerLabel,
    providerStatus,
    providerTick
  } from '$lib/features/accounts/providers'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoAccountUsage, AxoProvider } from '$lib/types/backend'
  import { ArrowRight01Icon } from '@hugeicons/core-free-icons'
  import ProviderIdentity from './ProviderIdentity.svelte'

  let {
    provider,
    usage,
    roles,
    matchingModels = 0,
    ruleCount = 0,
    disabled,
    onOpen,
    onTick
  }: {
    provider: AxoProvider
    usage: AxoAccountUsage | undefined
    /** Role names by model selector, without effort or tier. */
    roles: ReadonlyMap<string, string[]>
    /** Count of models matching the page search, when the match was on models only. */
    matchingModels?: number
    /** Count of per-provider regex rules configured for this provider. */
    ruleCount?: number
    disabled: boolean
    onOpen: () => void
    /** Ticks or unticks a provider id; settles once the change is applied. */
    onTick: (target: string, enabled: boolean) => Promise<void>
  } = $props()

  const name = $derived(providerLabel(provider))
  const tick = $derived(providerTick(provider))
  const foreign = $derived(foreignBlockers(provider.blockedBy))
  const status = $derived(providerStatus(provider))
  const configured = $derived(isConfigured(provider))
  const providerRoles = $derived(
    [...roles].flatMap(([selector, names]) => (selector.startsWith(`${provider.id}/`) ? names : []))
  )
  const subtitle = $derived(usage?.account ?? (configured ? null : accountSubtitle(provider.id)))
</script>

<div class="flex h-11 items-center gap-2.5 px-3 hover:bg-raised">
  <!-- Controlled: the box shows the server's state; a click only asks for the change. -->
  <Checkbox
    bind:checked={() => tick === 'all', () => void onTick(provider.id, tick !== 'all')}
    bind:indeterminate={() => tick === 'some', () => {}}
    disabled={disabled || foreign.length > 0}
    aria-label={`Use ${name} models`}
  />
  <button
    type="button"
    class="flex h-full min-w-0 flex-1 cursor-pointer items-center gap-2 bg-transparent text-left whitespace-nowrap outline-none focus-visible:shadow-focus-ring"
    onclick={onOpen}
  >
    <ProviderIdentity {provider} {usage} class="shrink-0 text-sm" />
    {#if provider.driver}
      <Badge>Driver</Badge>
    {/if}
    {#each providerRoles as role (role)}
      <Chip tone="accent" class="font-mono text-xs">@{role}</Chip>
    {/each}
    {#if subtitle}
      <span class="min-w-0 truncate font-mono text-xs text-subtle" title={subtitle}>{subtitle}</span>
    {/if}
    {#if ruleCount > 0}
      <Badge>{ruleCount} {ruleCount === 1 ? 'rule' : 'rules'}</Badge>
    {/if}
    {#if matchingModels > 0}
      <Badge variant="accent">{matchingModels} {matchingModels === 1 ? 'match' : 'matches'}</Badge>
    {/if}
    <span class="ml-auto flex w-28 shrink-0 items-center gap-2" title={provider.problem ?? status.label}>
      <StatusDot tone={status.tone} label={status.label} />
      <span class="truncate text-xs {provider.problem ? 'text-danger' : 'text-muted'}">{status.label}</span>
    </span>
    <span class="w-16 shrink-0 text-right font-mono text-xs text-muted" title="Models shown / known">
      {provider.shown} / {provider.models}
    </span>
    <Icon icon={ArrowRight01Icon} size={13} class="shrink-0 text-subtle" />
  </button>
</div>
