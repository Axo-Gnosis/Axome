<!--
  @component
  ProviderIdentity — a provider's initial tile, attributed name, and a muted line
  with its id (when it differs from the name) and a caller-supplied detail. Renders
  two siblings for the caller's header row, which owns spacing and status.
-->

<script lang="ts">
  import type { Snippet } from 'svelte'
  import type { AxoProvider } from '$lib/types/backend'

  let {
    provider,
    live,
    detail = null,
    badge
  }: {
    provider: AxoProvider
    /** Accent the tile: the provider is usable now. */
    live: boolean
    detail?: string | null
    /** Rendered after the name, on the same line. */
    badge?: Snippet
  } = $props()

  const showId = $derived(provider.id !== provider.name)
</script>

<span
  aria-hidden="true"
  class="grid size-8 shrink-0 place-items-center rounded-md border border-edge bg-raised font-mono text-md uppercase {live
    ? 'text-accent'
    : 'text-subtle'}"
>
  {provider.name[0]}
</span>
<div class="flex min-w-0 flex-1 flex-col gap-0.5">
  <div class="flex items-center gap-2">
    <span class="truncate text-md font-semibold text-bright" title={provider.id}
      >{provider.name}{#if provider.via}<span class="font-normal text-muted"> via {provider.via}</span>{/if}</span
    >
    {@render badge?.()}
  </div>
  {#if showId || detail}
    <span class="truncate text-xs text-muted"
      >{#if showId}<span class="font-mono">{provider.id}</span>{/if}{#if showId && detail}
        ·
      {/if}{detail ?? ''}</span
    >
  {/if}
</div>
