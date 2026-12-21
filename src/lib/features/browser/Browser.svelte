<script lang="ts">
  import { tick, untrack } from 'svelte'
  import { SvelteMap, SvelteSet } from 'svelte/reactivity'
  import { backend } from '$lib/api/backend'
  import { getHostConnection } from '$lib/api/hostConnection.svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { KeyHint } from '$lib/components/ui/kbd'
  import * as Popover from '$lib/components/ui/popover'
  import {
    PaletteDialog,
    paletteSurfaceVariants,
    PaletteFooter,
    PaletteSearch,
    commandItemVariants,
    commandGroupHeadingVariants
  } from '$lib/components/ui/command'
  import { openFolderPicker } from '$lib/features/app-actions/actions.svelte'
  import { recentFolders } from '$lib/features/inbox/state.svelte'
  import { outcomeUnknown } from '$lib/api/client.protocol'
  import { getErrorMessage, isFolderMissing } from '$lib/utils/client-error'
  import { machineStatus } from '$lib/features/machines/machineStatus'
  import {
    chatsHomeLabel,
    getMachines,
    isMachineConnected,
    machineName,
    resolveMachine,
    shortLocation
  } from '$lib/features/machines/state.svelte'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import { openMachines } from '$lib/features/machines/actions'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import {
    ArrowLeft02Icon,
    ArrowUp02Icon,
    ChevronRightIcon,
    EyeIcon,
    EyeOffIcon,
    FolderOpenIcon,
    MonitorIcon,
    ServerIcon,
    Settings01Icon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform } from '$lib/platform'
  import type { FolderEntry, MachineState } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { editableLocation, hostOf, locationKey, parseWorkspaceLink, splitLocation } from '$lib/utils/location'
  import { basename, folderName, normalizeAbsolutePath, parentFolder } from '$lib/utils/paths'
  import { createTrackedAsyncLoad } from '$lib/utils/trackedAsyncLoad.svelte'
  import PathBar from './PathBar.svelte'
  import { goToFolder } from './actions'
  import {
    closeBrowser,
    completeDestination,
    completeSelection,
    getBrowserRequest,
    isDestination,
    isSelection
  } from './state.svelte'

  type Location = { key: string; label: string; detail: string; section: string } & (
    | { kind: 'folder'; path: string }
    | { kind: 'file'; path: string }
    | { kind: 'machine'; host: string | null; state: MachineState }
    | { kind: 'manage' }
  )
  type EditOrigin = { path: string | null; selectedKey: string | null; search: string }

  const id = $props.id()
  const pathLike = /^(\/|~|axome:)/
  const homes = new SvelteMap<string, string>()
  const homeLookups = new Map<string, Promise<string>>()
  const folderLoad = createTrackedAsyncLoad<string | null>()
  const previewLoad = createTrackedAsyncLoad<string | null>()
  let request = $derived(getBrowserRequest())
  let selection = $derived(request && isSelection(request) ? request : null)
  // A destination is a folder on any machine, committed from the footer: rows only choose it.
  let destination = $derived(request && isDestination(request) ? request : null)
  // Picking a file lists files beside folders; Enter browses folders and Ctrl+Enter picks the open one.
  let pickingFiles = $derived(selection?.kind === 'select-file')
  let open = $derived(request !== null)
  // The control that asked, while it is still on screen; without one the palette is a centred dialog.
  let anchor = $derived(request && 'anchor' in request && request.anchor?.isConnected ? request.anchor : null)
  let label = $derived(
    destination ? destination.title : pickingFiles ? 'Select File' : selection ? 'Select Folder' : 'Open Folder'
  )
  let input = $state<HTMLInputElement | null>(null)
  let list = $state<HTMLDivElement | null>(null)
  // Null is the locations list. Machines are locations, never a filesystem parent.
  let path = $state<string | null>(null)
  // Guarded: bits-ui re-reads a trigger's `disabled` while tearing it down, after `path` is already null.
  const atRoot = $derived(!path || parentFolder(path) === path)
  let search = $state('')
  let selectedKey = $state<string | null>(null)
  let editOrigin = $state<EditOrigin | null>(null)
  let showHidden = $state(false)
  let entries = $state<FolderEntry[]>([])
  let entriesPath = $state<string | null>(null)
  let folderError = $state<string | null>(null)
  let pathError = $state<string | null>(null)
  let preview = $state<FolderEntry[]>([])
  let previewPath = $state<string | null>(null)
  let previewError = $state<string | null>(null)
  let enteringMachine = $state<string | null>(null)
  let choosingFolder = $state(false)
  let systemPickerOpen = $state(false)
  // A destination's action must not be abandoned midway.
  let dismissible = $derived(!(destination && choosingFolder))
  let navigation = 0
  let pointerPosition: { x: number; y: number } | null = null

  let currentFolder = $derived(getActiveFolderPath())
  const missingRecentPaths = new SvelteSet<string>()
  const machines = $derived(getMachines())
  const hosts = $derived([null, ...machines.map(({ id }) => id)])
  const recents = $derived(
    hosts
      .flatMap((host) => recentFolders(host))
      .filter((folder) => folder !== currentFolder && folder !== destination?.exclude)
  )
  const chatHomes = $derived(
    destination
      ? hosts
          .filter(isMachineConnected)
          .flatMap((host) => chatsHomeLabel(host) ?? [])
          .filter((home) => home !== destination.exclude)
      : []
  )
  let currentHost = $derived(
    selection ? selection.host : hostOf((editOrigin ? editOrigin.path : path) ?? currentFolder)
  )
  let editing = $derived(editOrigin !== null)
  let parsed = $derived(editing ? parseLocation(search) : null)
  let term = $derived((editing ? (parsed?.leaf ?? '') : search).trim().toLowerCase())

  function folderLocation(folderPath: string, section: string): Location {
    const remote = splitLocation(folderPath)
    const local = remote.path
    return {
      key: `folder:${folderPath}`,
      kind: 'folder',
      section,
      path: folderPath,
      label: folderName(folderPath),
      detail: `${machineName(remote.host)} · ${local}`
    }
  }

  let locations = $derived.by<Location[]>(() =>
    selection
      ? []
      : [
          ...chatHomes.map((home) => ({ ...folderLocation(home, 'Home'), label: 'Home' })),
          ...(currentFolder && currentFolder !== destination?.exclude && !chatHomes.includes(currentFolder)
            ? [folderLocation(currentFolder, 'Current')]
            : []),
          ...recents
            .filter((path) => !missingRecentPaths.has(path))
            .slice(0, term ? undefined : 8)
            .map((path) => folderLocation(path, 'Recent')),
          {
            key: 'machine:',
            kind: 'machine',
            section: 'Machines',
            label: machineName(null),
            detail: 'Working directory',
            host: null,
            state: 'connected'
          },
          ...machines.map(({ id, name, state, lastError }): Location => ({
            key: `machine:${id}`,
            kind: 'machine',
            section: 'Machines',
            label: name,
            detail: lastError ?? machineStatus(state).text,
            host: id,
            state
          })),
          ...(platform.native
            ? [
                {
                  key: 'manage',
                  kind: 'manage',
                  section: 'Machines',
                  label: 'Pair or Manage Machines…',
                  detail: ''
                } as const
              ]
            : [])
        ]
  )
  const exactHost = $derived(parsed?.machines ? resolveMachine(parsed.leaf) : null)
  let rows = $derived.by<Location[]>(() => {
    if (editing && !parsed) return []
    const listed = entriesPath === path ? entries : []
    const source =
      path === null
        ? locations
        : [
            ...listed.filter((entry) => entry.is_dir).map((entry) => folderLocation(entry.path, 'Folders')),
            ...(pickingFiles
              ? listed
                  .filter((entry) => !entry.is_dir)
                  .map((entry): Location => ({
                    key: `file:${entry.path}`,
                    kind: 'file',
                    section: 'Files',
                    path: entry.path,
                    label: entry.name,
                    detail: ''
                  }))
              : [])
          ]
    return source.filter((row) => {
      if (row.kind === 'folder' && !isPinnedHost(row.path)) return false
      if (parsed?.machines) {
        if (row.kind !== 'machine') return false
        return exactHost ? row.host === exactHost : row.label.toLowerCase().includes(term)
      }
      return !term || (path === null ? `${row.label} ${row.detail}` : row.label).toLowerCase().includes(term)
    })
  })
  // Enter can complete a unique partial name. Multiple matches require an explicit choice.
  const needsChoice = $derived(term && rows[0]?.kind === 'machine' && rows[1]?.kind === 'machine')
  // Inside a folder a destination defaults to that folder, so no row is chosen until asked for.
  let selected = $derived(
    rows.find((row) => row.key === selectedKey) ??
      (needsChoice || (destination && path && !term) ? null : (rows[0] ?? null))
  )
  let selectedPath = $derived(selected?.kind === 'folder' ? selected.path : null)
  let target = $derived(destination ? (selectedPath ?? (selected ? null : path)) : null)
  let visiblePreview = $derived(previewPath === selectedPath ? preview : [])

  function onOpenChange(value: boolean): void {
    if (!value) closeBrowser()
  }

  function onOpenAutoFocus(event: Event): void {
    event.preventDefault()
    focusSearch()
  }

  function focusSearch(): void {
    void tick().then(() => input?.focus())
  }

  function scrollSelection(): void {
    void tick().then(() => list?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }))
  }

  function showLocations(listMachines = false): void {
    if (selection) return
    const host = currentHost
    navigation++
    enteringMachine = null
    path = null
    search = ''
    editOrigin = null
    pathError = null
    selectedKey = listMachines ? `machine:${host ?? ''}` : null
    focusSearch()
    scrollSelection()
  }

  function isPinnedHost(folderPath: string): boolean {
    return !selection || hostOf(folderPath) === selection.host
  }

  function browse(folderPath: string, selectedFolderKey: string | null = null): void {
    if (!isPinnedHost(folderPath)) {
      pathError = 'Select a folder on the same machine.'
      return
    }
    navigation++
    enteringMachine = null
    path = folderPath
    selectedKey = selectedFolderKey
    search = ''
    editOrigin = null
    pathError = null
    if (basename(folderPath).startsWith('.')) showHidden = true
    focusSearch()
  }

  async function complete(chosen: string, folder = true): Promise<void> {
    const opening = request
    if (!opening || choosingFolder || systemPickerOpen) return
    choosingFolder = true
    pathError = null
    try {
      if (isSelection(opening)) await completeSelection(chosen, folder, opening)
      else if (isDestination(opening)) await completeDestination(chosen, opening)
      else await goToFolder(chosen)
    } catch (error) {
      if (opening !== request) return
      pathError =
        isDestination(opening) && outcomeUnknown(error)
          ? 'The connection dropped. Check the destination before trying again.'
          : getErrorMessage(error)
    } finally {
      if (opening === request) choosingFolder = false
    }
  }

  async function pickFolder(): Promise<void> {
    const opening = request
    const native = platform.native
    if (!opening || !native || currentHost !== null || choosingFolder || systemPickerOpen) return
    if (!isSelection(opening)) {
      closeBrowser()
      await openFolderPicker()
      return
    }
    systemPickerOpen = true
    pathError = null
    try {
      const chosen = await native.dialogs.selectDirectory()
      if (opening !== request) return
      systemPickerOpen = false
      if (chosen) await complete(chosen)
      else closeBrowser()
    } catch (error) {
      if (opening === request) pathError = getErrorMessage(error)
    } finally {
      if (opening === request) systemPickerOpen = false
    }
  }

  function goUp(): void {
    if (!path) return
    const parent = parentFolder(path)
    if (parent !== path) browse(parent, `folder:${path}`)
  }

  async function enterHost(host: string | null): Promise<void> {
    if (selection) return
    const generation = ++navigation
    const opening = request
    enteringMachine = machineName(host)
    pathError = null
    try {
      const workingPath = await backend.folders.workingDirectory(host)
      if (generation === navigation && opening === request) browse(workingPath)
    } catch (error) {
      if (generation === navigation && opening === request) pathError = getErrorMessage(error)
    } finally {
      if (generation === navigation) enteringMachine = null
    }
  }

  function activate(row: Location, drill = false): void {
    if (selection && row.kind !== 'folder' && row.kind !== 'file') return
    switch (row.kind) {
      case 'folder':
        if (drill || pickingFiles) browse(row.path)
        else void complete(row.path)
        break
      case 'file':
        if (!drill) void complete(row.path, false)
        break
      case 'machine':
        void enterHost(row.host)
        break
      case 'manage':
        if (!drill) {
          closeBrowser()
          openMachines()
        }
        break
    }
  }

  function homeOf(host: string | null): Promise<string> {
    const key = host ?? ''
    const cached = homes.get(key)
    if (cached) return Promise.resolve(cached)
    let lookup = homeLookups.get(key)
    if (!lookup) {
      lookup = backend.folders
        .home(host)
        .then((home) => {
          homes.set(key, home)
          return home
        })
        .finally(() => homeLookups.delete(key))
      homeLookups.set(key, lookup)
    }
    return lookup
  }

  function parseLocation(value: string): { machines: boolean; dir: string | null; leaf: string } | null {
    const hostDraft = /^axome:\/\/([^/]*)$/.exec(value)
    if (hostDraft) return selection ? null : { machines: true, dir: null, leaf: hostDraft[1] }
    if (value === '~' || value.startsWith('~/')) {
      const home = homes.get(currentHost ?? '')
      if (!home) return null
      value = `${home.replace(/\/$/, '')}/${value.slice(2)}`
    } else if (value.startsWith('axome://')) {
      const link = parseWorkspaceLink(value)
      if (!link) return null
      const id = resolveMachine(link.host)
      if (!id) return null
      value = locationKey(id, link.path)
    }
    const remote = splitLocation(value)
    const local = remote.path
    if (!local.startsWith('/')) return null
    const slash = local.lastIndexOf('/')
    const host = remote.host ?? currentHost
    if (selection && host !== selection.host) return null
    return {
      machines: false,
      dir: normalizeAbsolutePath(locationKey(host, local.slice(0, slash) || '/')),
      leaf: local.slice(slash + 1)
    }
  }

  async function applyLocation(): Promise<void> {
    const generation = ++navigation
    enteringMachine = null
    pathError = null
    if (search === '~' || search.startsWith('~/')) {
      try {
        await homeOf(currentHost)
      } catch (error) {
        if (generation === navigation) pathError = getErrorMessage(error)
        return
      }
    }
    if (generation !== navigation || !editing || !open) return
    const location = parseLocation(search)
    if (!location) return
    if (location.leaf.startsWith('.')) showHidden = true
    path = location.machines ? null : location.dir
    selectedKey = null
  }

  function handleInput(value: string): void {
    search = value
    navigation++
    enteringMachine = null
    pathError = null
    selectedKey = null
    if (!editing && pathLike.test(search)) editOrigin = { path, selectedKey: null, search: '' }
    if (editing) void applyLocation()
  }

  async function editLocation(): Promise<void> {
    if (!editing) editOrigin = { path, selectedKey, search }
    search = editableLocation(path ?? currentFolder ?? '')
    if (!search) {
      const generation = ++navigation
      const opening = request
      try {
        const workingPath = await backend.folders.workingDirectory(currentHost)
        if (generation !== navigation || opening !== request || !editing) return
        search = editableLocation(workingPath)
      } catch (error) {
        if (generation === navigation && opening === request) pathError = getErrorMessage(error)
      }
    }
    if (search) {
      search = `${search.replace(/\/$/, '')}/`
      await applyLocation()
    }
    await tick()
    input?.focus()
    input?.select()
  }

  function cancelEdit(): void {
    if (!editOrigin) return
    navigation++
    path = editOrigin.path
    selectedKey = editOrigin.selectedKey
    search = editOrigin.search
    editOrigin = null
    pathError = null
    focusSearch()
  }

  function submitLocation(): void {
    if (parsed?.machines && parsed.leaf && !selected) {
      if (exactHost) void enterHost(exactHost)
      else pathError = 'Choose a machine from the list or use its full ID.'
    } else if (!parsed) {
      pathError =
        search.startsWith('axome://') && !selection
          ? 'Enter a unique machine name or full ID and an absolute path.'
          : selection
            ? 'Enter an absolute path or ~ on the same machine.'
            : 'Enter an absolute path, ~, or axome://machine/path.'
    } else if (!parsed.machines && !parsed.leaf && path) {
      if (pickingFiles) return
      if (entriesPath === path) void complete(path)
      else pathError = folderError ?? 'Still loading this folder.'
    } else if (selected) {
      activate(selected)
    } else {
      pathError = 'No matching location.'
    }
  }

  function moveSelection(delta: number): void {
    const index = rows.findIndex((row) => row.key === selected?.key)
    selectedKey = rows[Math.max(0, Math.min(rows.length - 1, index + delta))]?.key ?? null
    scrollSelection()
  }

  function handleSearchKey(event: KeyboardEvent): void {
    const key = logicalKey(event)
    if (key === 'ArrowDown' || key === 'ArrowUp') {
      event.preventDefault()
      event.stopPropagation()
      moveSelection(key === 'ArrowDown' ? 1 : -1)
    } else if (key === 'Enter') {
      event.preventDefault()
      event.stopPropagation()
      if (event.ctrlKey && path && (!editing || parsed)) void complete(path)
      else if (editing) submitLocation()
      else if (selected) activate(selected)
      else if ((selection?.kind === 'select-folder' || destination) && path) void complete(path)
    } else if (key === 'Escape' && editing) {
      event.preventDefault()
      event.stopPropagation()
      cancelEdit()
    } else if (key === 'Tab' && editing && !event.shiftKey && selected?.kind === 'folder') {
      event.preventDefault()
      search = `${editableLocation(selected.path).replace(/\/$/, '')}/`
      void applyLocation()
    } else if (!editing && (search === '' || event.altKey) && (key === 'ArrowRight' || key === 'ArrowLeft')) {
      event.preventDefault()
      event.stopPropagation()
      if (key === 'ArrowLeft') goUp()
      else if (selected) activate(selected, true)
    }
  }

  function handleKey(event: KeyboardEvent): void {
    if (event.ctrlKey && !event.altKey && logicalKey(event).toLowerCase() === 'l') {
      event.preventDefault()
      event.stopPropagation()
      void editLocation()
    } else if (event.altKey && logicalKey(event) === 'Home') {
      event.preventDefault()
      event.stopPropagation()
      showLocations()
    }
  }

  function pointerSelect(event: PointerEvent, row: Location): void {
    // Scrolling under a stationary pointer must not undo keyboard selection.
    const moved = pointerPosition
      ? pointerPosition.x !== event.clientX || pointerPosition.y !== event.clientY
      : event.movementX !== 0 || event.movementY !== 0
    pointerPosition = { x: event.clientX, y: event.clientY }
    if (moved) selectedKey = row.key
  }

  $effect(() => {
    const opening = request
    untrack(() => {
      navigation++
      choosingFolder = false
      systemPickerOpen = false
      if (!opening) return
      if (isSelection(opening)) browse(opening.path)
      else {
        showLocations()
        if (isDestination(opening)) return
        if (opening.host !== undefined) void enterHost(opening.host)
        else if (opening.path) browse(opening.path)
      }
    })
  })

  $effect(() => {
    if (!request || selection || path !== null) return
    const connection = getHostConnection()
    if (connection !== null && connection !== 'connected') return

    const candidates = new Set(recents)
    const offline = new Set(machines.filter(({ state }) => state !== 'connected').map(({ id }) => id))
    untrack(() => {
      for (const missing of missingRecentPaths) {
        if (!candidates.has(missing)) missingRecentPaths.delete(missing)
      }
    })

    let cancelled = false
    for (const candidate of candidates) {
      const host = hostOf(candidate)
      if (host && offline.has(host)) continue
      void backend.folders.resolve(candidate).then(
        () => {
          if (!cancelled) missingRecentPaths.delete(candidate)
        },
        (error: unknown) => {
          if (cancelled) return
          // Only a filesystem response can hide a Recent row. Retry on reconnect.
          if (isFolderMissing(error) || getErrorMessage(error).startsWith('Invalid argument: Not a directory: ')) {
            missingRecentPaths.add(candidate)
          }
        }
      )
    }
    return () => {
      cancelled = true
    }
  })

  $effect(() => {
    const target = path
    const hidden = showHidden
    const key = open && target ? `${target}\u0000${hidden}` : null
    folderLoad.run(key, async (isCurrent) => {
      entries = []
      entriesPath = null
      folderError = null
      if (key === null || target === null) return
      try {
        const resolved = await backend.folders.resolve(target)
        if (!isCurrent()) return
        if (!isPinnedHost(resolved.path)) throw new Error('Select a folder on the same machine.')
        if (resolved.path !== target) {
          path = resolved.path
          return
        }
        const result = await backend.folders.listEntries(target, hidden)
        if (!isCurrent()) return
        entries = result
        entriesPath = target
        scrollSelection()
      } catch (error) {
        if (isCurrent()) folderError = getErrorMessage(error)
      }
    })
  })

  $effect(() => {
    const target = selectedPath
    const hidden = showHidden
    const key = open && path && target ? `${target}\u0000${hidden}` : null
    previewLoad.run(key, async (isCurrent) => {
      preview = []
      previewPath = null
      previewError = null
      if (key === null || target === null) return
      try {
        const result = await backend.folders.listEntries(target, hidden)
        if (!isCurrent()) return
        preview = result
        previewPath = target
      } catch (error) {
        if (isCurrent()) previewError = getErrorMessage(error)
      }
    })
  })
</script>

{#snippet locationIcon(row: Location)}
  {#if row.kind === 'folder'}
    <FileIcon filename={row.label} folder expanded={selected?.key === row.key} size={16} />
  {:else if row.kind === 'file'}<FileIcon filename={row.label} size={16} />
  {:else if row.kind === 'machine'}
    {#if row.host}<Icon icon={ServerIcon} />{:else}<Icon icon={MonitorIcon} />{/if}
  {:else}<Icon icon={Settings01Icon} />{/if}
{/snippet}

{#snippet palette()}
  <PaletteSearch>
    {#snippet children(inputClass)}
      <input
        bind:this={input}
        bind:value={() => search, handleInput}
        class={cn(inputClass, editing && 'font-mono')}
        role="combobox"
        aria-label={editing
          ? 'Location'
          : path
            ? `Filter ${pickingFiles ? 'files' : 'folders'} or enter a path`
            : 'Search locations or enter a path'}
        aria-expanded={true}
        aria-controls={`${id}-locations`}
        aria-activedescendant={selected ? `${id}-row-${rows.indexOf(selected)}` : undefined}
        aria-autocomplete="list"
        aria-invalid={pathError !== null}
        placeholder={editing
          ? 'Enter a path…'
          : path
            ? `Filter ${pickingFiles ? 'files' : 'folders'} or enter a path…`
            : 'Search locations or enter a path…'}
        spellcheck={false}
        autocomplete="off"
        onkeydown={handleSearchKey}
      />
    {/snippet}
  </PaletteSearch>

  <div class="flex min-w-0 items-center gap-1 border-b border-edge bg-surface/60 px-2 py-1">
    {#if path}
      {#if !selection}
        <IconButton size="md" tooltip="Locations" shortcut="Alt+Home" onclick={() => showLocations()}>
          <Icon icon={ArrowLeft02Icon} size={14} />
        </IconButton>
      {/if}
      <PathBar {path} onnavigate={browse} onhosts={() => showLocations(true)} hostPinned={selection !== null} />
    {:else}
      <span class="min-w-0 flex-1 px-1 text-xs text-muted">Locations</span>
    {/if}
    {#if !selection}
      <Button variant="ghost" size="xs" onclick={() => showLocations(true)}
        ><Icon icon={ServerIcon} size={12} />Machines</Button
      >
    {/if}
    {#if path}
      <IconButton size="md" tooltip="Parent Folder" shortcut="Left" disabled={atRoot} onclick={goUp}>
        <Icon icon={ArrowUp02Icon} size={14} />
      </IconButton>
      <IconButton size="md" tooltip="Edit Location" shortcut="Ctrl+L" onclick={() => void editLocation()}>
        <Icon icon={FolderOpenIcon} size={14} />
      </IconButton>
      <IconButton
        size="md"
        tooltip={`${showHidden ? 'Hide' : 'Show'} Hidden ${pickingFiles ? 'Files' : 'Folders'}`}
        active={showHidden}
        onclick={() => {
          showHidden = !showHidden
        }}
      >
        {#if showHidden}<Icon icon={EyeOffIcon} size={14} />{:else}<Icon icon={EyeIcon} size={14} />{/if}
      </IconButton>
      {#if !destination}
        <Button
          variant={selection ? 'accent' : 'ghost'}
          size="xs"
          disabled={choosingFolder || systemPickerOpen || (editing && !parsed)}
          onclick={() => path && void complete(path)}
          title={selection ? 'Select this folder (Ctrl+Enter)' : 'Open this folder (Ctrl+Enter)'}
          >{selection ? 'Select Folder' : 'Open Folder'}</Button
        >
      {/if}
    {/if}
    {#if platform.native && currentHost === null && !pickingFiles && !destination}
      <IconButton
        size="md"
        tooltip={selection ? 'Select with System Dialog' : 'Open with System Dialog'}
        disabled={choosingFolder || systemPickerOpen}
        onclick={() => void pickFolder()}
      >
        <Icon icon={FolderOpenIcon} size={14} />
      </IconButton>
    {/if}
  </div>

  {#if pathError || enteringMachine}
    <div class="px-3 py-2 text-sm {pathError ? 'text-danger' : 'text-muted'}" role="status">
      {pathError ?? `Opening ${enteringMachine}…`}
    </div>
  {:else if destination?.note}
    <div class="px-3 py-2 text-sm text-muted">{destination.note}</div>
  {/if}
  <div class={cn('grid min-h-0', path && 'grid-cols-2')}>
    <div
      bind:this={list}
      id={`${id}-locations`}
      role="listbox"
      aria-label={path ? 'Folders' : 'Locations'}
      aria-busy={folderLoad.loading || enteringMachine !== null || choosingFolder || systemPickerOpen}
      class="max-h-[50vh] min-h-0 [scroll-padding-block:0.5rem] overflow-y-auto p-1"
    >
      {#each rows as row, index (row.key)}
        {#if index === 0 || rows[index - 1].section !== row.section}
          {#if index > 0}<div class="-mx-1 my-1 h-px bg-edge"></div>{/if}
          <div class={commandGroupHeadingVariants()}>{row.section}</div>
        {/if}
        <button
          type="button"
          role="option"
          id={`${id}-row-${index}`}
          tabindex="-1"
          aria-selected={selected?.key === row.key}
          data-selected={selected?.key === row.key ? '' : undefined}
          class={cn(commandItemVariants(), 'w-full min-w-0 text-left focus-visible:shadow-focus-ring')}
          onpointermove={(event) => pointerSelect(event, row)}
          onmousedown={(event) => event.preventDefault()}
          onclick={() => {
            if ((selection || destination) && (row.kind === 'folder' || row.kind === 'file')) selectedKey = row.key
            else activate(row, row.kind === 'folder')
          }}
          ondblclick={() => {
            if (selection && (row.kind === 'folder' || row.kind === 'file')) activate(row)
            else if (destination && row.kind === 'folder') browse(row.path)
          }}
        >
          {@render locationIcon(row)}
          <span class="min-w-0 truncate">{row.kind === 'machine' ? machineName(row.host) : row.label}</span>
          {#if row.kind === 'machine' && row.host}
            <StatusDot tone={machineStatus(row.state).tone} label={machineStatus(row.state).text} />
          {/if}
          {#if !path && row.detail}<span class="ml-auto min-w-0 truncate text-xs text-subtle" title={row.detail}
              >{row.detail}</span
            >{/if}
          {#if row.kind === 'folder' || row.kind === 'machine'}<Icon
              icon={ChevronRightIcon}
              class={path ? 'ml-auto' : ''}
            />{/if}
        </button>
      {:else}
        <div class="px-2 py-6 text-center text-sm text-muted" role="status">
          {#if folderError}<span class="text-danger">{folderError}</span>
          {:else if folderLoad.loading}Loading…
          {:else if term}No matching {path ? (pickingFiles ? 'entries' : 'folders') : 'locations'}.
          {:else}{pickingFiles ? 'Empty folder.' : 'No folders.'}{/if}
        </div>
      {/each}
    </div>
    {#if path}
      <section
        class="max-h-[50vh] min-h-0 overflow-y-auto border-l border-edge bg-surface p-1"
        aria-label="Folder contents"
      >
        <div class={cn(commandGroupHeadingVariants(), 'truncate font-mono')}>
          {selected?.kind === 'folder' ? `${selected.label}/` : 'Folder contents'}
        </div>
        {#if previewError}<p class="px-2 py-2 text-sm text-danger">{previewError}</p>
        {:else if previewLoad.loading}<p class="px-2 py-2 text-sm text-muted">Loading…</p>
        {:else if visiblePreview.length === 0}<p class="px-2 py-2 text-sm text-subtle">
            {selectedPath ? 'Empty folder.' : selected?.kind === 'file' ? 'No preview.' : 'Select a folder.'}
          </p>
        {:else}
          {#each visiblePreview as entry (entry.path)}
            {#if entry.is_dir}
              <button
                type="button"
                tabindex="-1"
                class={cn(
                  commandItemVariants(),
                  'w-full min-w-0 text-left hover:bg-overlay focus-visible:shadow-focus-ring'
                )}
                onclick={() => browse(entry.path)}
              >
                <FileIcon filename={entry.name} folder size={16} /><span class="truncate">{entry.name}</span><Icon
                  icon={ChevronRightIcon}
                  class="ml-auto"
                />
              </button>
            {:else}
              <div class="flex min-w-0 items-center gap-2 px-2 py-1.5 text-sm text-muted">
                <FileIcon filename={entry.name} size={16} /><span class="truncate">{entry.name}</span>
              </div>
            {/if}
          {/each}
        {/if}
      </section>
    {/if}
  </div>
  {#if destination}
    {@const place = target ? shortLocation(target) : null}
    <PaletteFooter>
      <span class="min-w-0 truncate font-mono" title={target ?? undefined}>
        {#if place}{place.prefix}<span class="text-fg">{place.name}</span>{:else}Choose a folder{/if}
      </span>
      <Button
        variant="accent"
        size="xs"
        class="shrink-0"
        disabled={!target || choosingFolder || (editing && !parsed)}
        onclick={() => target && void complete(target)}
      >
        {choosingFolder ? 'Working…' : destination.action}
        <KeyHint keys="Enter" class="text-ground/70" />
      </Button>
    </PaletteFooter>
  {:else}
    <PaletteFooter
      hints={[
        {
          keys: ['↵'],
          label:
            pickingFiles && selected?.kind === 'folder'
              ? 'browse'
              : selection
                ? 'select'
                : selected?.kind === 'machine'
                  ? 'browse'
                  : 'open'
        },
        ...(pickingFiles && path ? [{ keys: ['Ctrl+Enter'], label: 'select folder' }] : []),
        ...(editing
          ? [{ keys: ['Tab'], label: 'complete' }]
          : [
              ...(selected?.kind === 'folder' ? [{ keys: [search ? 'Alt+→' : '→'], label: 'browse' }] : []),
              ...(path ? [{ keys: [search ? 'Alt+←' : '←'], label: 'parent' }] : []),
              { keys: ['Ctrl+L'], label: 'path' }
            ])
      ]}
      dismiss={editing ? 'cancel' : 'close'}
    />
  {/if}
{/snippet}

<!-- Mount after the initiating dialog so equal-z portals keep this palette on top. -->
{#if open && anchor}
  <!-- Asked for from a control: open against it, so the palette stays where the pointer is. -->
  <Popover.Root {open} {onOpenChange}>
    <Popover.Content
      customAnchor={anchor}
      side="top"
      align="start"
      aria-label={label}
      class={paletteSurfaceVariants({
        class: 'max-h-(--bits-popover-content-available-height) w-176 max-w-[calc(100vw-1.5rem)] p-0'
      })}
      interactOutsideBehavior={dismissible ? 'close' : 'ignore'}
      escapeKeydownBehavior={dismissible ? 'close' : 'ignore'}
      onInteractOutside={(event) => {
        // Its own control toggles it; closing here first would make that press reopen it.
        if (event.target instanceof Node && anchor.contains(event.target)) event.preventDefault()
      }}
      onkeydown={handleKey}
      {onOpenAutoFocus}
    >
      {@render palette()}
    </Popover.Content>
  </Popover.Root>
{:else if open}
  <PaletteDialog {open} {onOpenChange} {label} {dismissible} onkeydown={handleKey} {onOpenAutoFocus}>
    {@render palette()}
  </PaletteDialog>
{/if}
