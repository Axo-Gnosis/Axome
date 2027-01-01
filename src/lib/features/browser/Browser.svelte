<!--
  @component
  Browser — the folder and file picker: two columns at a fixed size. The left column is where
  you are, with one row selected; the right one shows what that row holds. Places (recent
  folders and machines) is the top of every path, so there is always a way back to it.

  Hovering only tints a row. A click selects it, a click on the right moves in, and a
  double-click or Enter does the footer's action. ↑ ↓ take the keyboard from the text to
  the rows, where ← → always go out and in; typing takes it back. See `pickerIntent`.
-->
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
    PaletteSearch,
    commandGroupHeadingVariants,
    paletteSurfaceVariants
  } from '$lib/components/ui/command'
  import {
    PickerFooter,
    PickerOption,
    pageRows,
    pickerIntent,
    stepIndex,
    type PickerStatus
  } from '$lib/components/ui/picker'
  import { openFolderPicker } from '$lib/features/app-actions/actions.svelte'
  import { recentFolders } from '$lib/features/inbox/state.svelte'
  import { outcomeUnknown } from '$lib/api/client.protocol'
  import { getErrorMessage, isFolderMissing } from '$lib/utils/client-error'
  import { machineStatus } from '$lib/features/machines/machineStatus'
  import {
    chatsHomeLabel,
    displayLocation,
    editableLocation,
    getMachines,
    isMachineConnected,
    machineName,
    resolveMachine,
    shortLocation
  } from '$lib/features/machines/state.svelte'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import {
    ArrowLeft02Icon,
    ChevronRightIcon,
    EyeIcon,
    EyeOffIcon,
    MonitorIcon,
    PencilIcon,
    ServerIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform } from '$lib/platform'
  import type { FolderEntry } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { hostOf, locationKey, parseWorkspaceLink, splitLocation } from '$lib/utils/location'
  import { basename, folderName, normalizeAbsolutePath, parentFolder } from '$lib/utils/paths'
  import { createTrackedAsyncLoad } from '$lib/utils/trackedAsyncLoad.svelte'
  import { registerBackHandler } from '$lib/utils/backNavigation.svelte'
  import { isMobile } from '$lib/utils/viewport.svelte'
  import BrowserPreview from './BrowserPreview.svelte'
  import PathBar from './PathBar.svelte'
  import { goToFolder } from './actions'

  const browserPopoverClass = paletteSurfaceVariants({
    class:
      'h-[min(30rem,var(--bits-popover-content-available-height,30rem))] w-180 max-w-[calc(100vw-1.5rem)] p-0 max-md:h-[min(32rem,78dvh)] max-md:w-[calc(100vw-1rem)] max-md:max-w-[calc(100vw-1rem)]'
  })
  const BROWSER_DIALOG_SIZE =
    'h-[min(30rem,80dvh)] w-180 max-w-[calc(100vw-1rem)] max-md:h-[min(34rem,calc(100dvh-1rem))]'
  import { entryRow, folderKey, machineKey, type Row } from './rows'
  import {
    closeBrowser,
    completeDestination,
    completeSelection,
    getBrowserRequest,
    isDestination,
    isSelection
  } from './state.svelte'

  type EditOrigin = { path: string | null; selectedKey: string | null; search: string }

  const id = $props.id()
  const pathLike = /^(\/|~|axome:)/
  const homes = new SvelteMap<string, string>()
  const homeLookups = new Map<string, Promise<string>>()
  const workingDirs = new Map<string, Promise<string>>()
  const folderLoad = createTrackedAsyncLoad<string | null>()
  let request = $derived(getBrowserRequest())
  let selection = $derived(request && isSelection(request) ? request : null)
  // A destination is a folder on any machine; rows only choose it, the footer commits.
  let destination = $derived(request && isDestination(request) ? request : null)
  let pickingFiles = $derived(selection?.kind === 'select-file')
  let open = $derived(request !== null)
  // The control that asked, while it is still on screen; without one the picker is a centred dialog.
  let anchor = $derived(request && 'anchor' in request && request.anchor?.isConnected ? request.anchor : null)
  let label = $derived(
    destination ? destination.title : pickingFiles ? 'Select File' : selection ? 'Select Folder' : 'Open Folder'
  )
  let input = $state<HTMLInputElement | null>(null)
  let list = $state<HTMLDivElement | null>(null)
  // Null is Places. Machines live there, never under a filesystem parent.
  let path = $state<string | null>(null)
  let search = $state('')
  let selectedKey = $state<string | null>(null)
  let editOrigin = $state<EditOrigin | null>(null)
  // The keyboard is on the rows, not the text: set by ↑ ↓ and row clicks, cleared by typing.
  let steering = $state(false)
  let showHidden = $state(false)
  let entries = $state<FolderEntry[]>([])
  let entriesPath = $state<string | null>(null)
  let folderError = $state<string | null>(null)
  let pathError = $state<string | null>(null)
  let enteringMachine = $state<string | null>(null)
  let choosingFolder = $state(false)
  let systemPickerOpen = $state(false)
  // A destination's action must not be abandoned midway.
  let dismissible = $derived(!(destination && choosingFolder))
  let navigation = 0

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

  /** A pinned picker only offers places on its own machine. */
  function hostAllowed(host: string | null): boolean {
    return !selection || host === selection.host
  }

  function placeText(folderPath: string): string {
    const { prefix, name } = shortLocation(folderPath)
    return prefix + name
  }

  function folderRow(folderPath: string, section: string): Row {
    return {
      key: folderKey(folderPath),
      kind: 'folder',
      section,
      path: folderPath,
      label: folderName(folderPath),
      detail: placeText(folderPath)
    }
  }

  let places = $derived.by<Row[]>(() => {
    const found: Row[] = chatHomes.map((home) => ({
      ...folderRow(home, 'Space'),
      label: 'Space',
      detail: 'New chats start here'
    }))
    if (currentFolder && hostAllowed(hostOf(currentFolder)) && !chatHomes.includes(currentFolder)) {
      // Where the thing already is: shown so the list reads right, never chosen.
      const here = currentFolder === destination?.exclude
      found.push({ ...folderRow(currentFolder, 'Current'), ...(here ? { detail: 'Here now', disabled: true } : {}) })
    }
    found.push(
      ...recents
        .filter((folder) => hostAllowed(hostOf(folder)) && !missingRecentPaths.has(folder))
        .slice(0, term ? undefined : 8)
        .map((folder) => folderRow(folder, 'Recent'))
    )
    if (hostAllowed(null)) {
      found.push({
        key: machineKey(null),
        kind: 'machine',
        section: 'Machines',
        label: machineName(null),
        detail: '',
        host: null,
        state: 'connected',
        lastError: null
      })
    }
    for (const { id, state, lastError } of machines) {
      if (!hostAllowed(id)) continue
      found.push({
        key: machineKey(id),
        kind: 'machine',
        section: 'Machines',
        label: machineName(id),
        detail: machineStatus(state).text,
        host: id,
        state,
        lastError
      })
    }
    return found
  })

  const exactHost = $derived(parsed?.machines ? resolveMachine(parsed.leaf) : null)
  let rows = $derived.by<Row[]>(() => {
    if (editing && !parsed) return []
    const listed = entriesPath === path ? entries : []
    const source =
      path === null
        ? places
        : [
            ...listed.filter((entry) => entry.is_dir).map(entryRow),
            ...(pickingFiles ? listed.filter((entry) => !entry.is_dir).map(entryRow) : [])
          ]
    return source.filter((row) => {
      if (row.kind === 'folder' && !hostAllowed(hostOf(row.path))) return false
      if (parsed?.machines) {
        if (row.kind !== 'machine') return false
        return exactHost ? row.host === exactHost : row.label.toLowerCase().includes(term)
      }
      return !term || (path === null ? `${row.label} ${row.detail}` : row.label).toLowerCase().includes(term)
    })
  })
  // Enter can complete a unique partial machine name; several matches need an explicit choice.
  const needsChoice = $derived(term && rows[0]?.kind === 'machine' && rows[1]?.kind === 'machine')
  let selected = $derived(
    rows.find((row) => row.key === selectedKey && !row.disabled) ??
      (needsChoice ? null : (rows.find((row) => !row.disabled) ?? null))
  )
  const mobile = $derived(isMobile())

  $effect(() =>
    registerBackHandler({
      priority: 'popover',
      isActive: () => open && choosingFolder,
      onBack: () => {}
    })
  )

  $effect(() =>
    registerBackHandler({
      priority: 'subview',
      isActive: () => open && mobile && path !== null && !choosingFolder,
      onBack: goOut
    })
  )
  // What Enter / primary footer button acts on. A machine is gone into, never chosen.
  // On mobile inside a browsed directory (folder-picking mode), tapping a subfolder drills in
  // while the footer commits the current directory itself.
  let chosen = $derived.by<Exclude<Row, { kind: 'machine' }> | null>(() => {
    if (mobile && path !== null && !pickingFiles) {
      if (destination?.exclude === path) return null
      return {
        key: folderKey(path),
        kind: 'folder',
        label: folderName(path),
        path,
        detail: '',
        section: 'Current'
      }
    }
    return selected && selected.kind !== 'machine' ? selected : null
  })
  let action = $derived.by(() => {
    if (destination) return destination.action
    if (pickingFiles) return chosen?.kind === 'file' ? 'Attach' : 'Attach Folder'
    if (selection) return 'Select Folder'
    return 'Open'
  })
  let status = $derived.by<PickerStatus | null>(() => {
    if (pathError) return { text: pathError, tone: 'danger' }
    if (enteringMachine) return { text: `Opening ${enteringMachine}…`, tone: 'muted' }
    if (destination?.note) return { text: destination.note, tone: 'muted' }
    return null
  })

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

  function showPlaces(selectKey: string | null = null): void {
    navigation++
    enteringMachine = null
    path = null
    search = ''
    editOrigin = null
    pathError = null
    selectedKey = selectKey
    focusSearch()
    scrollSelection()
  }

  function browse(folderPath: string, selectKey: string | null = null): void {
    if (!hostAllowed(hostOf(folderPath))) {
      pathError = 'Select a folder on the same machine.'
      return
    }
    navigation++
    enteringMachine = null
    path = folderPath
    selectedKey = selectKey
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

  function workingDirectoryOf(host: string | null): Promise<string> {
    const key = host ?? ''
    let lookup = workingDirs.get(key)
    if (!lookup) {
      lookup = backend.folders.workingDirectory(host)
      // A failure is not remembered: the machine may be back next time.
      void lookup.catch(() => workingDirs.delete(key))
      workingDirs.set(key, lookup)
    }
    return lookup
  }

  async function enterHost(host: string | null): Promise<void> {
    const generation = ++navigation
    const opening = request
    enteringMachine = machineName(host)
    pathError = null
    try {
      const workingPath = await workingDirectoryOf(host)
      if (generation === navigation && opening === request) browse(workingPath)
    } catch (error) {
      if (generation === navigation && opening === request) pathError = getErrorMessage(error)
    } finally {
      if (generation === navigation) enteringMachine = null
    }
  }

  /** →, or a click on the right: one level into the row. */
  function goIn(row: Row): void {
    if (row.kind === 'folder') browse(row.path)
    else if (row.kind === 'machine') {
      if (row.state === 'unreachable') pathError = `Can't reach ${row.label}.`
      else void enterHost(row.host)
    }
  }

  /** ←, ⌫ on an empty field, or Back: one level out, with the folder just left selected. */
  function goOut(): void {
    if (path === null) return
    const parent = parentFolder(path)
    if (parent === path) showPlaces(machineKey(hostOf(path)))
    else browse(parent, folderKey(path))
  }

  /** Enter or a double-click: the footer's action on the row. */
  function act(row: Row): void {
    if (row.disabled) return
    if (row.kind === 'folder') void complete(row.path)
    else if (row.kind === 'file') void complete(row.path, false)
    else goIn(row)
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
    steering = false
    search = value
    navigation++
    enteringMachine = null
    pathError = null
    selectedKey = null
    if (!editing && pathLike.test(search)) editOrigin = { path, selectedKey: null, search: '' }
    if (editing) void applyLocation()
  }

  async function editLocation(): Promise<void> {
    steering = false
    if (!editing) editOrigin = { path, selectedKey, search }
    search = editableLocation(path ?? currentFolder ?? '')
    if (!search) {
      const generation = ++navigation
      const opening = request
      try {
        const workingPath = await workingDirectoryOf(currentHost)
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

  /** ← on a typed path: up to the folder holding the one typed, with that folder selected. */
  async function editOut(): Promise<void> {
    const dir = parsed && !parsed.machines ? parsed.dir : null
    if (!dir) return
    const parent = parentFolder(dir)
    if (parent === dir) return
    search = `${editableLocation(parent).replace(/\/$/, '')}/`
    await applyLocation()
    if (editing && path === parent) selectedKey = folderKey(dir)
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
      // A path ending in `/` names the folder itself.
      if (entriesPath === path) void complete(path)
      else pathError = folderError ?? 'Still loading this folder.'
    } else if (selected) {
      act(selected)
    } else {
      pathError = 'No matching location.'
    }
  }

  function completeTyped(): void {
    if (selected?.kind !== 'folder') return
    search = `${editableLocation(selected.path).replace(/\/$/, '')}/`
    void applyLocation()
  }

  function handleSearchKey(event: KeyboardEvent): void {
    const key = logicalKey(event)
    if (editing && key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      cancelEdit()
      return
    }
    if (
      editing &&
      !event.isComposing &&
      !event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.shiftKey &&
      key === 'Tab' &&
      selected?.kind === 'folder'
    ) {
      event.preventDefault()
      event.stopPropagation()
      completeTyped()
      return
    }
    const intent = pickerIntent(event, input, steering)
    if (!intent) return
    event.preventDefault()
    event.stopPropagation()
    if (intent !== 'act') steering = true
    switch (intent) {
      case 'act':
        if (editing) submitLocation()
        else if (selected) act(selected)
        return
      // → from the rows completes the selected folder into a typed path, or goes into it.
      case 'in':
        if (editing) completeTyped()
        else if (selected) goIn(selected)
        return
      case 'out':
        if (editing) void editOut()
        else goOut()
        return
      default: {
        const from = selected ? rows.indexOf(selected) : -1
        const next = stepIndex(
          intent,
          from,
          rows.length,
          (index) => !!rows[index].disabled,
          pageRows(list?.clientHeight ?? 0)
        )
        if (next >= 0) {
          selectedKey = rows[next].key
          scrollSelection()
        }
      }
    }
  }

  function handleKey(event: KeyboardEvent): void {
    if (event.ctrlKey && !event.altKey && logicalKey(event).toLowerCase() === 'l') {
      event.preventDefault()
      event.stopPropagation()
      void editLocation()
    }
  }

  $effect(() => {
    const opening = request
    untrack(() => {
      navigation++
      choosingFolder = false
      systemPickerOpen = false
      workingDirs.clear()
      if (!opening) return
      if (isSelection(opening)) browse(opening.path)
      else {
        showPlaces()
        if (isDestination(opening)) return
        if (opening.host !== undefined) void enterHost(opening.host)
        else if (opening.path) browse(opening.path)
      }
    })
  })

  $effect(() => {
    if (!request || path !== null) return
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
    const folder = path
    const hidden = showHidden
    const key = open && folder ? `${folder}\u0000${hidden}` : null
    folderLoad.run(key, async (isCurrent) => {
      entries = []
      entriesPath = null
      folderError = null
      if (key === null || folder === null) return
      try {
        const resolved = await backend.folders.resolve(folder)
        if (!isCurrent()) return
        if (!hostAllowed(hostOf(resolved.path))) throw new Error('Select a folder on the same machine.')
        if (resolved.path !== folder) {
          path = resolved.path
          return
        }
        const result = await backend.folders.listEntries(folder, hidden)
        if (!isCurrent()) return
        entries = result
        entriesPath = folder
        scrollSelection()
      } catch (error) {
        if (isCurrent()) folderError = getErrorMessage(error)
      }
    })
  })
</script>

{#snippet rowIcon(row: Row)}
  {#if row.kind === 'folder'}
    <FileIcon filename={row.label} folder size={16} />
  {:else if row.kind === 'file'}<FileIcon filename={row.label} size={16} />
  {:else if row.host}<Icon icon={ServerIcon} />{:else}<Icon icon={MonitorIcon} />{/if}
{/snippet}

{#snippet picker()}
  <PaletteSearch onClose={mobile && !choosingFolder ? closeBrowser : undefined}>
    {#snippet children(inputClass)}
      <input
        bind:this={input}
        bind:value={() => search, handleInput}
        class={cn(inputClass, editing && 'font-mono', steering && 'caret-transparent')}
        role="combobox"
        aria-label={editing ? 'Location' : path ? 'Filter or enter a path' : 'Search places or enter a path'}
        aria-expanded={true}
        aria-controls={`${id}-rows`}
        aria-activedescendant={selected ? `${id}-row-${rows.indexOf(selected)}` : undefined}
        aria-autocomplete="list"
        aria-invalid={pathError !== null}
        placeholder={editing
          ? 'Enter a path…'
          : path
            ? `Filter ${folderName(path)} or enter a path…`
            : 'Search places or enter a path…'}
        spellcheck={false}
        autocomplete="off"
        onkeydown={handleSearchKey}
        onpointerdown={() => (steering = false)}
      />
    {/snippet}
  </PaletteSearch>

  <div class="flex h-9 shrink-0 items-center gap-1 border-b border-edge bg-surface/60 px-1.5">
    <IconButton size="md" tooltip="Back" shortcut="Left" disabled={path === null} onclick={goOut}>
      <Icon icon={ArrowLeft02Icon} size={14} />
    </IconButton>
    <PathBar
      {path}
      onnavigate={(folder) => browse(folder)}
      onplaces={() => showPlaces()}
      onmachine={(host) => showPlaces(machineKey(host))}
    />
    <IconButton size="md" tooltip="Edit Path" shortcut="Ctrl+L" onclick={() => void editLocation()}>
      <Icon icon={PencilIcon} size={14} />
    </IconButton>
    <IconButton
      size="md"
      tooltip={showHidden ? 'Hide Hidden Files' : 'Show Hidden Files'}
      active={showHidden}
      onclick={() => {
        showHidden = !showHidden
      }}
    >
      {#if showHidden}<Icon icon={EyeOffIcon} size={14} />{:else}<Icon icon={EyeIcon} size={14} />{/if}
    </IconButton>
  </div>

  <div
    class={cn(
      'grid min-h-0 flex-1 grid-rows-[minmax(0,1fr)]',
      mobile ? 'grid-cols-1' : 'grid-cols-[18.75rem_minmax(0,1fr)]'
    )}
  >
    <div
      bind:this={list}
      id={`${id}-rows`}
      role="listbox"
      aria-label={path ? folderName(path) : 'Places'}
      aria-busy={folderLoad.loading || enteringMachine !== null || choosingFolder || systemPickerOpen}
      class="min-h-0 [scroll-padding-block:0.5rem] overflow-y-auto p-1"
    >
      {#each rows as row, index (row.key)}
        {#if path === null && (index === 0 || rows[index - 1].section !== row.section)}
          {#if index > 0}<div class="-mx-1 my-1 h-px bg-edge"></div>{/if}
          <div class={commandGroupHeadingVariants()}>{row.section}</div>
        {/if}
        {@const hasMobileDrill = mobile && path === null && row.kind === 'folder' && !row.disabled}
        <div role="presentation" class={hasMobileDrill ? 'relative flex items-center' : 'contents'}>
          <PickerOption
            id={`${id}-row-${index}`}
            selected={selected?.key === row.key}
            disabled={row.disabled}
            class={hasMobileDrill ? 'pr-9' : undefined}
            onselect={() => {
              selectedKey = row.key
              steering = true
              if (mobile && !row.disabled) {
                if (row.kind === 'machine') goIn(row)
                else if (path !== null && row.kind === 'folder') goIn(row)
              }
            }}
            onact={() => act(row)}
          >
            {@render rowIcon(row)}
            <span class="min-w-0 truncate">{row.label}</span>
            {#if row.kind === 'machine' && row.host}
              <StatusDot tone={machineStatus(row.state).tone} label={machineStatus(row.state).text} />
            {/if}
            {#if row.detail}
              <span class="ms-auto min-w-0 truncate text-xs text-subtle" title={row.detail}>{row.detail}</span>
            {/if}
            {#if (row.kind === 'folder' || row.kind === 'machine') && !row.disabled && !hasMobileDrill}
              <Icon icon={ChevronRightIcon} class={cn('text-subtle', !row.detail && 'ms-auto')} />
            {/if}
          </PickerOption>
          {#if hasMobileDrill}
            <IconButton
              size="md"
              tooltip={`Browse inside ${row.label}`}
              class="absolute right-1"
              onclick={() => goIn(row)}
            >
              <Icon icon={ChevronRightIcon} size={14} />
            </IconButton>
          {/if}
        </div>
      {:else}
        <div class="px-2 py-6 text-center text-sm text-muted" role="status">
          {#if folderError}<span class="text-danger">{folderError}</span>
          {:else if folderLoad.loading}Loading…
          {:else if term}No matches.
          {:else}{pickingFiles ? 'Empty folder.' : 'No folders here.'}{/if}
        </div>
      {/each}
      {#if path === null && selection}
        <p class="mx-2 mt-2 text-2xs leading-relaxed text-subtle">
          Only {machineName(selection.host)} is listed: what you pick here has to be on it.
        </p>
      {/if}
    </div>

    {#if !mobile}
      <BrowserPreview
        selected={open ? selected : null}
        {showHidden}
        {pickingFiles}
        {action}
        {workingDirectoryOf}
        onselect={(folder, entry) => browse(folder, entryRow(entry).key)}
        onact={(entry) => void complete(entry.path, entry.is_dir)}
      />
    {/if}
  </div>

  <PickerFooter
    {status}
    hints={editing
      ? [
          { keys: ['↑', '↓'], label: 'move' },
          { keys: ['⇥'], label: 'complete' }
        ]
      : [
          { keys: ['↑', '↓'], label: 'move' },
          ...(path !== null ? [{ keys: ['←'], label: 'out' }] : []),
          ...(selected?.kind === 'folder' || selected?.kind === 'machine' ? [{ keys: ['→'], label: 'in' }] : [])
        ]}
  >
    {#snippet target()}
      {#if selected && selected.kind === 'machine'}
        <span class="text-subtle">
          {selected.state === 'unreachable' ? `${selected.label} is offline` : `Go into ${selected.label} to choose`}
        </span>
      {:else if chosen}
        {@const place = shortLocation(chosen.path)}
        <span class="font-mono" title={displayLocation(chosen.path)}>
          {place.prefix}<span class="text-fg">{place.name}</span>
        </span>
      {:else}
        <span class="text-subtle">{pickingFiles ? 'Choose a file' : 'Choose a folder'}</span>
      {/if}
    {/snippet}
    {#snippet actions()}
      {#if platform.native && currentHost === null && !pickingFiles && !destination}
        <Button
          variant="ghost"
          size="xs"
          disabled={choosingFolder || systemPickerOpen}
          onclick={() => void pickFolder()}>System Dialog…</Button
        >
      {/if}
      <Button
        variant="accent"
        size="xs"
        disabled={!chosen || choosingFolder || systemPickerOpen || (editing && !parsed)}
        onclick={() => chosen && act(chosen)}
      >
        {choosingFolder ? 'Working…' : action}
        <KeyHint keys="↵" class="text-on-accent/70 max-md:hidden touch:hidden" />
      </Button>
    {/snippet}
  </PickerFooter>
{/snippet}

<!-- Mount after the initiating dialog so equal-z portals keep this picker on top. -->
{#if open && anchor}
  <!-- Asked for from a control: open against it, so the picker stays where the pointer is. -->
  <Popover.Root {open} {onOpenChange}>
    <Popover.Content
      customAnchor={anchor}
      side="top"
      align="start"
      aria-label={label}
      class={browserPopoverClass}
      interactOutsideBehavior={dismissible ? 'close' : 'ignore'}
      escapeKeydownBehavior={dismissible ? 'close' : 'ignore'}
      onInteractOutside={(event) => {
        // Its own control toggles it; closing here first would make that press reopen it.
        if (event.target instanceof Node && anchor.contains(event.target)) event.preventDefault()
      }}
      onkeydown={handleKey}
      {onOpenAutoFocus}
    >
      {@render picker()}
    </Popover.Content>
  </Popover.Root>
{:else if open}
  <PaletteDialog
    {open}
    {onOpenChange}
    {label}
    {dismissible}
    class={BROWSER_DIALOG_SIZE}
    onkeydown={handleKey}
    {onOpenAutoFocus}
  >
    {@render picker()}
  </PaletteDialog>
{/if}
