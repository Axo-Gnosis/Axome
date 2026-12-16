<!--
  @component
  ProviderIdentity — a provider's attributed name (`<name> via <bridge>`) and its plan
  badge, or else its credential source badge. Renders siblings for the caller's row,
  which owns layout; `class` sizes the name.
-->

<script lang="ts">
  import { Badge } from '$lib/components/ui/badge'
  import { sourceLabel } from '$lib/features/accounts/providers'
  import type { AxoAccountUsage, AxoProvider } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'

  let {
    provider,
    usage,
    title,
    class: className
  }: {
    provider: AxoProvider
    usage: AxoAccountUsage | undefined
    /** Tooltip on the name. */
    title?: string
    class?: string
  } = $props()

  const rawSource = $derived(provider.source?.kind === 'oauth' ? null : sourceLabel(provider))
  // `via pi` already names the source; skip the redundant `External: pi` badge.
  const source = $derived(provider.via && provider.source?.kind === 'external' ? null : rawSource)
</script>

<span class={cn('font-semibold text-bright', className)} {title}
  >{provider.name}{#if provider.via}{' '}<span class="font-normal text-muted">via {provider.via}</span>{/if}</span
>
{#if usage?.plan}
  <Badge variant="accent">{usage.plan}</Badge>
{:else if source}
  <Badge>{source}</Badge>
{/if}
