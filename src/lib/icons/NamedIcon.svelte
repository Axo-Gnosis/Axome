<!--
  @component
  NamedIcon — renders a Hugeicons icon by kebab-case slug as shown in hugeicons.com URLs
  ("play", "search-01", "git-branch"), or by a comma-separated list of candidate slugs, the first
  that exists winning. A slug without a variant number also tries "<slug>-01". Used for names from
  user config (.axome/tasks.jsonc) and for chat icons, generated or picked.
  Each icon loads as its own chunk; missing or unknown names render `fallback`.
-->
<script lang="ts" module>
  import { iconExists, loadIcon } from '@hugeicons/core-free-icons/loader'

  /** "search-01" → "Search01Icon" (the loader's key). */
  export function iconExportName(slug: string): string {
    return (
      slug
        .trim()
        .split('-')
        .filter(Boolean)
        .map((s) => s[0].toUpperCase() + s.slice(1))
        .join('') + 'Icon'
    )
  }

  /** The loader key of the first candidate in a comma-separated list that exists, trying `<slug>` then `<slug>-01`. */
  export function resolveIconKey(name: string | null | undefined): string | null {
    for (const slug of (name ?? '').split(',')) {
      const base = slug.trim()
      if (!base) continue
      for (const candidate of [base, `${base}-01`]) {
        const key = iconExportName(candidate)
        if (iconExists(key)) return key
      }
    }
    return null
  }
</script>

<script lang="ts">
  import Icon, { type IconData } from './Icon.svelte'

  let {
    name,
    fallback,
    size = 14,
    class: className
  }: { name: string | null | undefined; fallback: IconData; size?: number; class?: string } = $props()

  const key = $derived(resolveIconKey(name))
  let loaded = $state<{ key: string; icon: IconData } | null>(null)

  $effect(() => {
    if (key === null) return
    const k = key
    let cancelled = false
    loadIcon(k)
      .then((icon) => {
        if (!cancelled) loaded = { key: k, icon }
      })
      .catch(() => {
        if (!cancelled) loaded = { key: k, icon: fallback }
      })
    return () => {
      cancelled = true
    }
  })

  // While a known icon is loading, render an empty SVG of the same size so the layout doesn't shift.
  const icon = $derived(key === null ? fallback : loaded?.key === key ? loaded.icon : [])
</script>

<Icon {icon} {size} class={className} />
