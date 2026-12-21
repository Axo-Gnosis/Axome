<!--
  @component
  PathBar — where the picker is, from Places down: Places › machine › home or volume › folders.
  Every part but the last jumps there.

  @param path - the open folder; null is Places itself
  @param onnavigate - open a folder
  @param onplaces - back to Places
  @param onmachine - back to Places with this machine selected
-->
<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import {
    ChevronRightIcon,
    HardDriveIcon,
    Home01Icon,
    Layers01Icon,
    MonitorIcon,
    ServerIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import type { PathRoot } from '$lib/types/backend'
  import { machineName, displayLocation } from '$lib/features/machines/state.svelte'
  import { hostOf, locationKey } from '$lib/utils/location'
  import { isEqualOrParent, normalizeAbsolutePath } from '$lib/utils/paths'

  let {
    path,
    onnavigate,
    onplaces,
    onmachine
  }: {
    path: string | null
    onnavigate: (path: string) => void
    onplaces: () => void
    onmachine: (host: string | null) => void
  } = $props()

  let server = $derived(path === null ? null : hostOf(path))
  let root = $derived(locationKey(server, '/'))
  let pathRoot = $state<PathRoot | null>(null)
  let anchor = $derived(
    path && pathRoot && pathRoot.path !== root && isEqualOrParent(pathRoot.path, path) ? pathRoot : null
  )
  let base = $derived(anchor?.path ?? root)
  let crumbs = $derived.by(() => {
    if (path === null) return []
    let ancestor = base.replace(/\/$/, '')
    return normalizeAbsolutePath(path)
      .slice(base.length)
      .split('/')
      .filter(Boolean)
      .map((label) => {
        ancestor += `/${label}`
        return { label, path: ancestor }
      })
  })

  $effect(() => {
    const target = path
    if (target === null) return
    let cancelled = false
    backend.folders
      .pathRoot(target)
      .then((next) => {
        if (!cancelled) pathRoot = next
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  })

  function keepEndVisible(element: HTMLElement): void {
    void crumbs
    element.scrollLeft = element.scrollWidth
  }
</script>

{#snippet separator()}
  <Icon icon={ChevronRightIcon} size={10} class="shrink-0 text-subtle" aria-hidden="true" />
{/snippet}

{#snippet baseLabel()}
  {#if anchor}
    {#if anchor.kind === 'home'}<Icon icon={Home01Icon} size={12} />{:else}<Icon
        icon={HardDriveIcon}
        size={12}
      />{/if}{anchor.label}
  {:else}/{/if}
{/snippet}

<nav
  aria-label="Location"
  class="flex min-w-0 flex-1 scrollbar-none items-center gap-0.5 overflow-x-auto text-xs"
  {@attach keepEndVisible}
>
  {#if path === null}
    <span class="flex shrink-0 items-center gap-1.5 px-1.5 text-bright" aria-current="location">
      <Icon icon={Layers01Icon} size={12} />Places
    </span>
  {:else}
    <Button variant="ghost" size="xs" class="shrink-0 px-1.5" onclick={onplaces}>
      <Icon icon={Layers01Icon} size={12} />Places
    </Button>
    {@render separator()}
    <Button
      variant="ghost"
      size="xs"
      class="shrink-0 px-1.5"
      title="Machines in Places"
      onclick={() => onmachine(server)}
    >
      {#if server}<Icon icon={ServerIcon} size={12} />{:else}<Icon icon={MonitorIcon} size={12} />{/if}
      {machineName(server)}
    </Button>
    {@render separator()}
    {#if crumbs.length === 0}
      <span class="flex shrink-0 items-center gap-1.5 px-1.5 font-mono text-bright" aria-current="location">
        {@render baseLabel()}
      </span>
    {:else}
      <Button
        variant="ghost"
        size="xs"
        class="shrink-0 px-1.5 font-mono"
        title={displayLocation(base)}
        onclick={() => onnavigate(base)}
      >
        {@render baseLabel()}
      </Button>
      {#each crumbs as crumb, index (crumb.path)}
        {@render separator()}
        {#if index === crumbs.length - 1}
          <span class="shrink-0 px-1.5 font-mono text-bright" aria-current="location">{crumb.label}</span>
        {:else}
          <Button
            variant="ghost"
            size="xs"
            class="shrink-0 px-1.5 font-mono"
            title={displayLocation(crumb.path)}
            onclick={() => onnavigate(crumb.path)}>{crumb.label}</Button
          >
        {/if}
      {/each}
    {/if}
  {/if}
</nav>
