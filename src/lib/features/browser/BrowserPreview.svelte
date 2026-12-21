<!--
  @component
  BrowserPreview — the right column of the folder picker: the selected folder's contents,
  a file's details (and thumbnail for images), or an unreachable machine's status.

  @param selected - the left column's selected row; null while closed or when nothing is selected
  @param showHidden - include hidden entries in the listed folder
  @param pickingFiles - files in the listed folder can be picked
  @param action - the footer button's words, for the file card's hint
  @param workingDirectoryOf - cached lookup shared with Browser
  @param onselect - single click on a listed entry
  @param onact - double click on a listed entry
-->
<script lang="ts">
  import type { Snippet } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { commandGroupHeadingVariants } from '$lib/components/ui/command'
  import { Kbd } from '$lib/components/ui/kbd'
  import { PickerOption } from '$lib/components/ui/picker'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import { machineStatus } from '$lib/features/machines/machineStatus'
  import { displayLocation, shortLocation } from '$lib/features/machines/state.svelte'
  import { diskLocation } from '$lib/features/workbench/document'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform, type AssetHandle } from '$lib/platform'
  import type { FolderEntry } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { mediaKind } from '$lib/utils/media'
  import { basename, fileExtension } from '$lib/utils/paths'
  import { createTrackedAsyncLoad } from '$lib/utils/trackedAsyncLoad.svelte'
  import { ChevronRightIcon, MonitorIcon, ServerIcon } from '@hugeicons/core-free-icons'
  import type { Row } from './rows'

  type FileFacts = { path: string; size: number | null }

  // Thumbnails wait for the selection to settle, and skip files too big to be worth reading.
  const THUMBNAIL_DELAY_MS = 150
  const THUMBNAIL_MAX_BYTES = 8 * 1024 * 1024
  const DETAILS_CLASS =
    'mt-3.5 grid grid-cols-[4.5rem_minmax(0,1fr)] gap-x-3 gap-y-2 border-t border-edge pt-3.5 text-xs'

  let {
    selected,
    showHidden,
    pickingFiles,
    action,
    workingDirectoryOf,
    onselect,
    onact
  }: {
    selected: Row | null
    showHidden: boolean
    pickingFiles: boolean
    action: string
    workingDirectoryOf: (host: string | null) => Promise<string>
    onselect: (folder: string, entry: FolderEntry) => void
    onact: (entry: FolderEntry) => void
  } = $props()

  const nextLoad = createTrackedAsyncLoad<string | null>()
  const fileLoad = createTrackedAsyncLoad<string | null>()
  let nextEntries = $state<FolderEntry[]>([])
  let nextPath = $state<string | null>(null)
  let nextKey = $state<string | null>(null)
  let nextError = $state<string | null>(null)
  let fileFacts = $state<FileFacts | null>(null)
  let fileError = $state<string | null>(null)
  let thumbnail = $state<{ path: string; url: string } | null>(null)
  let dimensions = $state<{ path: string; width: number; height: number } | null>(null)

  let nextShown = $derived(selected && nextKey === selected.key ? nextEntries : [])

  // Follow the selected folder, or a reachable machine's working folder.
  let nextSource = $derived.by<{ key: string; folder: string | null; host: string | null } | null>(() => {
    if (!selected) return null
    if (selected.kind === 'folder') return { key: selected.key, folder: selected.path, host: null }
    if (selected.kind === 'machine' && selected.state !== 'unreachable')
      return { key: selected.key, folder: null, host: selected.host }
    return null
  })

  let selectedFile = $derived(selected?.kind === 'file' ? selected.path : null)

  function formatBytes(size: number): string {
    if (size < 1024) return `${size} B`
    const units = ['KB', 'MB', 'GB']
    let value = size / 1024
    let unit = 0
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024
      unit++
    }
    return `${value < 10 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`
  }

  function fileKind(filePath: string): string {
    const extension = fileExtension(filePath).toUpperCase()
    if (mediaKind(filePath) === 'image') return `${extension} image`
    return extension ? `${extension} file` : 'File'
  }

  $effect(() => {
    const source = nextSource
    const hidden = showHidden
    const key = source ? `${source.key}\u0000${hidden}` : null
    nextLoad.run(key, async (isCurrent) => {
      nextEntries = []
      nextPath = null
      nextKey = null
      nextError = null
      if (!source) return
      try {
        const folder = source.folder ?? (await workingDirectoryOf(source.host))
        if (!isCurrent()) return
        const result = await backend.folders.listEntries(folder, hidden)
        if (!isCurrent()) return
        nextEntries = result
        nextPath = folder
        nextKey = source.key
      } catch (error) {
        if (isCurrent()) nextError = getErrorMessage(error)
      }
    })
  })

  $effect(() => {
    const file = selectedFile
    fileLoad.run(file, async (isCurrent) => {
      fileFacts = null
      fileError = null
      if (!file) return
      const { folderPath, filePath } = diskLocation(file)
      try {
        const stat = await backend.files.stat(folderPath, filePath)
        if (!isCurrent()) return
        fileFacts = { path: file, size: stat.regular ? stat.size : null }
      } catch (error) {
        if (isCurrent()) fileError = getErrorMessage(error)
      }
    })
  })

  // Images get a thumbnail; nothing else is read.
  $effect(() => {
    const facts = fileFacts
    if (!facts || facts.size === null || facts.size > THUMBNAIL_MAX_BYTES || mediaKind(facts.path) !== 'image') return
    const { folderPath, filePath } = diskLocation(facts.path)
    const controller = new AbortController()
    let handle: AssetHandle | null = null
    const timer = setTimeout(() => {
      void platform.assets.load(folderPath, filePath, controller.signal).then(
        (loaded) => {
          if (controller.signal.aborted) return loaded.dispose()
          handle = loaded
          thumbnail = { path: facts.path, url: loaded.url }
        },
        () => {}
      )
    }, THUMBNAIL_DELAY_MS)
    return () => {
      clearTimeout(timer)
      controller.abort()
      handle?.dispose()
      thumbnail = null
    }
  })
</script>

{#snippet cardHeader(icon: Snippet | null, title: string, subtitle: string)}
  <div class="flex min-w-0 items-center gap-3">
    {#if icon}
      <span class="grid size-11 shrink-0 place-items-center rounded-lg border border-edge bg-surface text-muted">
        {@render icon()}
      </span>
    {/if}
    <span class="flex min-w-0 flex-col gap-0.5">
      <span class="truncate text-sm font-semibold text-bright">{title}</span>
      <span class="text-2xs text-subtle">{subtitle}</span>
    </span>
  </div>
{/snippet}

{#snippet entryOption(entry: FolderEntry, folder: string)}
  {@const pickable = entry.is_dir || pickingFiles}
  <PickerOption
    disabled={!pickable}
    class={cn(!entry.is_dir && 'text-muted')}
    onselect={() => onselect(folder, entry)}
    onact={() => onact(entry)}
  >
    <FileIcon filename={entry.name} folder={entry.is_dir} size={16} />
    <span class="min-w-0 truncate">{entry.name}</span>
    {#if entry.is_dir}<Icon icon={ChevronRightIcon} class="ms-auto text-subtle" />{/if}
  </PickerOption>
{/snippet}

{#snippet fileCard(filePath: string)}
  {@const image = thumbnail?.path === filePath ? thumbnail.url : null}
  {@const size = dimensions?.path === filePath ? dimensions : null}
  {#snippet fileTile()}
    <FileIcon filename={basename(filePath)} size={20} />
  {/snippet}
  <div class="flex h-full flex-col p-4">
    {#if image}
      <div class="mb-3 grid h-40 shrink-0 place-items-center overflow-hidden rounded-lg border border-edge bg-ground">
        <img
          src={image}
          alt=""
          draggable="false"
          class="max-h-full max-w-full object-contain"
          onload={(event) => {
            const img = event.currentTarget as HTMLImageElement
            dimensions = { path: filePath, width: img.naturalWidth, height: img.naturalHeight }
          }}
        />
      </div>
    {/if}
    {@render cardHeader(image ? null : fileTile, basename(filePath), fileKind(filePath))}
    <span class="mt-3 font-mono text-2xs break-all text-subtle">{displayLocation(filePath)}</span>
    <dl class={DETAILS_CLASS}>
      {#if size}
        <dt class="text-muted">Dimensions</dt>
        <dd class="font-mono text-fg">{size.width} × {size.height}</dd>
      {/if}
      <dt class="text-muted">Size</dt>
      <dd class="font-mono text-fg">
        {#if fileError}<span class="text-danger">{fileError}</span>
        {:else if fileFacts?.path !== filePath}…
        {:else if fileFacts.size === null}Not a regular file
        {:else}{formatBytes(fileFacts.size)}{/if}
      </dd>
    </dl>
    <div class="mt-auto flex items-center gap-1.5 border-t border-edge pt-3 text-xs text-muted">
      <Kbd>↵</Kbd>to {action.toLowerCase()}
    </div>
  </div>
{/snippet}

{#snippet machineCard(row: Row & { kind: 'machine' })}
  {@const tone = machineStatus(row.state)}
  {#snippet machineTile()}
    <Icon icon={row.host ? ServerIcon : MonitorIcon} size={20} />
  {/snippet}
  <div class="flex h-full flex-col p-4">
    {@render cardHeader(machineTile, row.label, row.host ? 'Paired machine' : 'This computer')}
    <dl class={DETAILS_CLASS}>
      <dt class="text-muted">Status</dt>
      <dd class="flex items-center gap-1.5 text-fg"><StatusDot tone={tone.tone} label={tone.text} />{tone.text}</dd>
      {#if row.lastError}
        <dt class="text-muted">Reason</dt>
        <dd class="font-mono break-words text-fg">{row.lastError}</dd>
      {/if}
    </dl>
    <p class="mt-auto border-t border-edge pt-3 text-xs text-muted">
      Its folders show up here again once it's back online.
    </p>
  </div>
{/snippet}

<section aria-label="Inside the selection" class="min-h-0 overflow-y-auto border-l border-edge bg-surface/45 p-1">
  {#if selected?.kind === 'file'}
    {@render fileCard(selected.path)}
  {:else if selected?.kind === 'machine' && selected.state === 'unreachable'}
    {@render machineCard(selected)}
  {:else if selected}
    {#if nextError}<p class="px-2 py-2 text-sm text-danger">{nextError}</p>
    {:else if nextKey !== selected.key}
      <p class="px-2 py-2 text-sm text-muted">{nextLoad.loading ? 'Loading…' : ''}</p>
    {:else if nextPath}
      {@const place = shortLocation(nextPath)}
      <div class={cn(commandGroupHeadingVariants(), 'truncate font-mono')} title={displayLocation(nextPath)}>
        {place.prefix}{place.name}
      </div>
      {#each nextShown as entry (entry.path)}
        {@render entryOption(entry, nextPath)}
      {:else}
        <p class="px-2 py-2 text-sm text-subtle">Empty folder.</p>
      {/each}
    {/if}
  {/if}
</section>
