<script lang="ts" module>
  import type { IconData } from '$lib/icons/Icon.svelte'

  /** One row of the composer's suggestion panel; consecutive rows sharing `group` sit under one heading. */
  export type Suggestion = {
    key: string
    group: string
    label: string
    icon?: IconData
    /** A file row: drawn with the file tree's icon instead of `icon`. */
    file?: { name: string; folder: boolean }
    /** Field names shown as pills after the label. */
    fields?: string[]
    detail?: string
    origin?: string
    stopped?: boolean
    /** Why the row can't be picked right now. */
    blocked?: string
    /** A folder's path that Tab types in to list its contents. */
    complete?: string
  }
</script>

<script lang="ts">
  import { Portal } from '$lib/components/ui/portal'
  import Icon from '$lib/icons/Icon.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import { notifyOverlayGeometryChanged, registerOverlay } from '$lib/utils/overlayRegistry.svelte'
  import {
    PaletteFooter,
    commandGroupHeadingVariants,
    commandItemVariants,
    paletteEmptyVariants,
    paletteSurfaceVariants
  } from '$lib/components/ui/command'

  let {
    id,
    anchor,
    side = 'above',
    label,
    items,
    active,
    onPick
  }: {
    id: string
    /** What the panel hangs off: the composer, or an element around it such as a note card. */
    anchor: HTMLElement
    /** Where the panel prefers to sit; it flips when the other side has more room and this one too little. */
    side?: 'above' | 'below'
    label: string
    items: Suggestion[]
    active: number
    onPick: (index: number) => void
  } = $props()

  const groups = $derived(
    items.reduce<{ heading: string; rows: { item: Suggestion; index: number }[] }[]>((groups, item, index) => {
      if (groups.at(-1)?.heading !== item.group) groups.push({ heading: item.group, rows: [] })
      groups.at(-1)!.rows.push({ item, index })
      return groups
    }, [])
  )

  // Fixed to the viewport so a composer inside a scroller (the Notes sidebar, an inline edit) can't clip it.
  const GAP = 8
  // Wide enough for a path and its folder even when the composer is narrow.
  const MIN_WIDTH = 420
  let place = $state<{ left: number; width: number; top?: number; bottom?: number; maxHeight: number } | null>(null)
  $effect(() => {
    const update = () => {
      const rect = anchor.getBoundingClientRect()
      const cap = Math.min(416, window.innerHeight / 2)
      const room = { above: rect.top - 2 * GAP, below: window.innerHeight - rect.bottom - 2 * GAP }
      const other = side === 'above' ? 'below' : 'above'
      const chosen = room[side] >= cap || room[side] >= room[other] ? side : other
      const width = Math.min(Math.max(rect.width, MIN_WIDTH), window.innerWidth - 2 * GAP)
      const left = Math.max(GAP, Math.min(rect.left, window.innerWidth - GAP - width))
      const maxHeight = Math.min(cap, room[chosen])
      place =
        chosen === 'above'
          ? { left, width, bottom: window.innerHeight - rect.top + GAP, maxHeight }
          : { left, width, top: rect.bottom + GAP / 2, maxHeight }
    }
    update()
    const observer = new ResizeObserver(update)
    observer.observe(anchor)
    window.addEventListener('scroll', update, true)
    window.addEventListener('resize', update)
    return () => {
      observer.disconnect()
      window.removeEventListener('scroll', update, true)
      window.removeEventListener('resize', update)
    }
  })

  let panelEl = $state<HTMLDivElement | null>(null)

  $effect(() =>
    registerOverlay({
      getElements: () => [panelEl],
      isActive: () => Boolean(place)
    })
  )

  $effect(() => {
    void place
    notifyOverlayGeometryChanged()
  })

  $effect(() => {
    document.getElementById(`${id}-${active}`)?.scrollIntoView({ block: 'nearest' })
  })
</script>

<!-- Pointer-down keeps focus in the composer; the composer owns the keyboard. Hovering only tints a row. -->
<Portal>
  <div
    bind:this={panelEl}
    data-slot="prompt-suggestions"
    role="presentation"
    onpointerdown={(event) => event.preventDefault()}
    class={paletteSurfaceVariants({ class: 'fixed z-50' })}
    class:invisible={!place}
    style:left="{place?.left ?? 0}px"
    style:width="{place?.width ?? 0}px"
    style:top={place?.top === undefined ? undefined : `${place.top}px`}
    style:bottom={place?.bottom === undefined ? undefined : `${place.bottom}px`}
    style:max-height="{place?.maxHeight ?? 0}px"
  >
    <div
      {id}
      role="listbox"
      aria-label={label}
      tabindex="-1"
      class="min-h-0 flex-1 [scroll-padding-block:0.5rem] overflow-y-auto p-1"
    >
      {#each groups as group (group.heading)}
        <div role="group" aria-label={group.heading}>
          <div aria-hidden="true" class={commandGroupHeadingVariants()}>{group.heading}</div>
          {#each group.rows as { item, index } (item.key)}
            <!-- The composer drives these through aria-activedescendant and owns their keys. -->
            <!-- svelte-ignore a11y_click_events_have_key_events -->
            <div
              id={`${id}-${index}`}
              role="option"
              tabindex="-1"
              aria-selected={index === active}
              aria-disabled={item.blocked ? true : undefined}
              data-selected={index === active ? '' : undefined}
              class={commandItemVariants({ class: item.blocked ? 'opacity-50' : '' })}
              onclick={() => onPick(index)}
            >
              {#if item.file}<FileIcon
                  filename={item.file.name}
                  folder={item.file.folder}
                  size={14}
                />{:else if item.icon}<Icon icon={item.icon} />{/if}
              <span class="shrink-0">{item.label}</span>
              {#if item.origin}<span class="shrink-0 font-mono text-xs text-muted">{item.origin}</span>{/if}
              {#each item.fields ?? [] as field (field)}
                <span class="shrink-0 rounded-sm bg-fg/10 px-1.5 text-xs text-muted">{field}</span>
              {/each}
              {#if item.stopped}
                <span class="ml-auto min-w-0 truncate ps-4 text-xs text-muted">stopped · Retry in Settings</span>
              {:else if item.detail}
                <span class="ml-auto min-w-0 truncate ps-4 text-xs text-subtle">{item.detail}</span>
              {/if}
              {#if item.blocked}<span class="shrink-0 text-xs text-muted {item.detail ? '' : 'ml-auto'}"
                  >{item.blocked}</span
                >{/if}
            </div>
          {/each}
        </div>
      {:else}
        <p class={paletteEmptyVariants({ class: 'px-2 py-1.5 text-left' })}>No matches</p>
      {/each}
    </div>
    <PaletteFooter
      hints={[
        { keys: ['↵'], label: 'select' },
        ...(items[active]?.complete ? [{ keys: ['Tab'], label: 'open folder' }] : [])
      ]}
    />
  </div>
</Portal>
