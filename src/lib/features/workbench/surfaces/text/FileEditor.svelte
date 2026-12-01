<script lang="ts">
  import { untrack } from 'svelte'
  import type { editor } from 'monaco-editor'
  import { platform } from '$lib/platform'
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { Separator } from '$lib/components/ui/separator'
  import * as Dialog from '$lib/components/ui/dialog'
  import * as Tabs from '$lib/components/ui/tabs'
  import * as Resizable from '$lib/components/ui/resizable'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import PanelHeader from '$lib/components/layout/PanelHeader.svelte'
  import MonacoEditor from '$lib/features/editor/renderers/monaco/text/MonacoEditor.svelte'
  import { retainedTextModelBase } from '$lib/features/editor/renderers/monaco/text/modelCache'
  import { filePathToLanguage, isBinaryFile, isMarkdownFile, mediaKind } from '$lib/features/editor/languageMap'
  import { lspSelectorsMatch } from '$lib/features/editor/lsp/registry'
  import { dirname, hostRoot, splitRemotePath } from '$lib/utils/paths'
  import { watchFileDir } from '$lib/features/files/explorer.svelte'
  import {
    diskLocation,
    diskProjectRelative,
    textProjectFile,
    textTargetName,
    type DiskTarget
  } from '$lib/features/workbench/document'
  import type { TextTab } from '$lib/features/workbench/model'
  import { canObserveActiveWork } from '$lib/features/active-work/state.svelte'
  import MarkdownRenderer from '$lib/components/markdown/MarkdownRenderer.svelte'
  import MediaViewer from '$lib/features/workbench/surfaces/text/MediaViewer.svelte'
  import {
    approveLargeTextFile,
    isLargeTextFileApproved,
    getTextDiskBase,
    isTextSurfaceDirty,
    markTextSurfaceSaved,
    setTextSurfaceDirty
  } from '$lib/features/workbench/surfaces/text/buffers.svelte'
  import { getRightTab, promoteRightTab, writeTextRightTab } from '$lib/features/workbench/rightPane.svelte'
  import { closeRightTabWithChecks } from '$lib/features/workbench/actions.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { getGitSummary } from '$lib/features/git/state.svelte'

  type Mode = 'edit' | 'preview' | 'split'

  let { tab }: { tab: TextTab } = $props()
  const tabId = $derived(tab.id)
  const folderPath = $derived(tab.folderPath)
  const target = $derived(tab.target)
  const diskPath = $derived(target.kind === 'disk' ? target.path : null)
  const snapshot = $derived(target.kind === 'snapshot' ? target : null)
  const projectFile = $derived(textProjectFile(tab))
  const name = $derived(textTargetName(target))
  const io = $derived(diskPath ? diskLocation(diskPath) : null)
  const markdownFolder = $derived(diskPath ? (hostRoot(diskPath) ?? '/') : folderPath)
  const markdownFile = $derived(diskPath ? (splitRemotePath(diskPath)?.path ?? diskPath).slice(1) : projectFile)

  const WHOLE_FILE_LIMIT = 16 * 1024 * 1024
  const STREAM_FILE_LIMIT = 256 * 1024 * 1024
  let streamed = $state(false)
  let largeFileSize = $state<number | null>(null)
  let readBlocked = $state(false)
  let progress = $state<{ bytes: number; total: number } | null>(null)
  let activeStream: string | null = null
  // Metadata identity of the last streamed read; a watcher event that leaves it
  // unchanged (a sibling changed) must not re-stream up to 256 MiB.
  let streamedStatVersion: string | null = null
  let isReadonly = $derived(snapshot !== null || streamed)
  let isUntitled = $derived(target.kind === 'untitled')

  let content = $state('')
  let editContent = $state('')
  const diskBase = $derived(diskPath ? getTextDiskBase(diskPath) : undefined)
  const baseContent = $derived(diskBase?.value ?? content)
  let loading = $state(true)
  let saving = $state(false)
  let error = $state<string | null>(null)
  // A save the backend refused because the file moved underneath us — its
  // version changed, or it was deleted — holding what it was trying to write
  // until the user picks a resolution.
  let conflict = $state<{ target: DiskTarget; content: string; kind: 'conflict' | 'deleted' } | null>(null)
  // Untitled buffers are dirty as soon as they contain any text; without
  // this we'd treat "empty unsaved file" as clean and silently drop it
  // on tab close.
  let dirty = $derived(!isReadonly && editContent !== baseContent)

  let isMarkdown = $derived(!streamed && !isUntitled && isMarkdownFile(name))
  let isBinary = $derived(!isUntitled && isBinaryFile(name))
  let mediaKindValue = $derived(diskPath ? mediaKind(name) : null)
  let language = $derived(!isUntitled ? filePathToLanguage(folderPath, projectFile ?? name) : 'plaintext')
  let isNix = $derived(language === 'nix')
  let gitDiffRevision = $derived(
    !projectFile || !diskPath
      ? ''
      : (getGitSummary(folderPath)?.changes ?? [])
          .filter((change) => change.path === projectFile)
          .map((change) => `${change.status}:${change.staged}:${change.additions ?? ''}:${change.deletions ?? ''}`)
          .join('|')
  )
  let mode = $state<Mode>('split')
  let syncScroll = $state(false)
  let splitEditor = $state<editor.IStandaloneCodeEditor | null>(null)
  let splitPreview = $state<HTMLDivElement | null>(null)

  function onSplitEditorReady(instance: editor.IStandaloneCodeEditor) {
    splitEditor = instance
    return () => {
      splitEditor = null
    }
  }

  $effect(() => {
    if (!syncScroll || mode !== 'split' || !splitEditor || !splitPreview) return
    const editor = splitEditor
    const preview = splitPreview
    let updatingEditor = false
    let expectedPreviewTop = -1

    function syncFromEditor() {
      if (updatingEditor) return
      const range = editor.getScrollHeight() - editor.getLayoutInfo().height
      if (range <= 0) return
      const progress = Math.max(0, Math.min(1, editor.getScrollTop() / range))
      preview.scrollTop = progress * Math.max(0, preview.scrollHeight - preview.clientHeight)
      // DOM scroll events arrive later; ignore the echo, including pixel rounding.
      expectedPreviewTop = preview.scrollTop
    }

    function syncFromPreview() {
      if (Math.abs(preview.scrollTop - expectedPreviewTop) < 1) return
      const range = preview.scrollHeight - preview.clientHeight
      if (range <= 0) return
      const progress = Math.max(0, Math.min(1, preview.scrollTop / range))
      updatingEditor = true
      try {
        editor.setScrollTop(progress * Math.max(0, editor.getScrollHeight() - editor.getLayoutInfo().height))
      } finally {
        updatingEditor = false
      }
    }

    const scrollListener = editor.onDidScrollChange((event) => {
      if (event.scrollTopChanged || event.scrollHeightChanged) syncFromEditor()
    })
    preview.addEventListener('scroll', syncFromPreview, { passive: true })
    // Re-align after pane resizing, async markdown rendering, or image loading.
    const resizeObserver = new ResizeObserver(syncFromEditor)
    resizeObserver.observe(preview)
    const markdownBody = preview.querySelector('.markdown-body')
    if (markdownBody) resizeObserver.observe(markdownBody)
    syncFromEditor()
    return () => {
      scrollListener.dispose()
      preview.removeEventListener('scroll', syncFromPreview)
      resizeObserver.disconnect()
    }
  })

  // Debounce preview updates in split mode so the markdown parser doesn't
  // re-run on every keystroke.
  let debouncedEdit = $state('')
  let debounceTimer: ReturnType<typeof setTimeout> | null = null
  // Inactive dirty tabs remount from the retained Monaco model; don't
  // clear their dirty flag before the model has had a chance to reattach.
  let retainedDirtyPending = $state(false)
  let promotedOnEdit = $state(false)
  $effect.pre(() => {
    const id = tabId
    untrack(() => {
      retainedDirtyPending = isTextSurfaceDirty(id)
    })
  })
  $effect(() => {
    if (debounceTimer) clearTimeout(debounceTimer)
    const snapshot = editContent
    debounceTimer = setTimeout(() => {
      debouncedEdit = snapshot
    }, 150)
    return () => {
      if (debounceTimer) clearTimeout(debounceTimer)
    }
  })

  let previewSource = $derived(mode === 'preview' ? baseContent : debouncedEdit)

  // Bumped by every read of this surface. A read whose token went stale lost
  // its race — a newer load started, or the tab was rebound to another path —
  // and must not apply its bytes over whatever replaced it.
  let readToken = 0

  function cancelRead() {
    ++readToken
    const requestId = activeStream
    activeStream = null
    progress = null
    if (requestId) void backend.files.cancelReadStream(requestId).catch(() => {})
  }

  function formatSize(size: number) {
    return `${(size / (1024 * 1024)).toFixed(1)} MiB (${size.toLocaleString()} bytes)`
  }

  async function readDisk(token: number, folder: string, target: string, approved = streamed, watchReload = false) {
    // One trip for the common case: only a file over the whole-file ceiling
    // pays for the stat that the approval prompt and the stream need.
    const whole = streamed
      ? null
      : await backend.files.read(folder, target).catch((e: unknown) => {
          if ((e as { kind?: unknown } | null)?.kind !== 'tooLarge') throw e
          return null
        })
    if (token !== readToken) return null
    if (watchReload && (saving || dirty || retainedDirtyPending || conflict !== null)) return null
    if (whole) return whole
    const stat = await backend.files.stat(folder, target)
    if (token !== readToken) return null
    if (watchReload && (saving || dirty || retainedDirtyPending || conflict !== null)) return null
    if (watchReload && streamed && stat.version === streamedStatVersion) return null
    if (!stat.regular || stat.size > STREAM_FILE_LIMIT) {
      readBlocked = true
      throw new Error(
        !stat.regular ? 'Cannot open a non-regular file.' : `File is ${formatSize(stat.size)}; the maximum is 256 MiB.`
      )
    }
    if (stat.size <= WHOLE_FILE_LIMIT && !streamed) return backend.files.read(folder, target)
    if (!approved) {
      largeFileSize = stat.size
      readBlocked = true
      return null
    }
    const requestId = crypto.randomUUID()
    const tab = getRightTab(tabId)
    let stop: (() => void) | undefined
    try {
      stop = await backend.files.onReadProgress((event) => {
        if (
          token === readToken &&
          activeStream === requestId &&
          event.requestId === requestId &&
          event.folderPath === folder &&
          event.filePath === target
        ) {
          progress = { bytes: event.bytes, total: event.total }
        }
      })
      // Cancellation while the listener is being installed must not start a stream.
      if (token !== readToken) return null
      activeStream = requestId
      progress = { bytes: 0, total: stat.size }
      const file = await backend.files.readStream(requestId, folder, target, stat.version, stat.size)
      if (token !== readToken || !tab || getRightTab(tabId) !== tab) return null
      if (diskPath) approveLargeTextFile(tabId, diskPath)
      streamed = true
      streamedStatVersion = stat.version
      mode = 'edit'
      return file
    } finally {
      stop?.()
      if (activeStream === requestId) {
        activeStream = null
        progress = null
      }
    }
  }

  function applyRead(token: number, value: string) {
    if (token !== readToken) return
    readBlocked = false
    error = null
    largeFileSize = null
    content = value
    editContent = value
    debouncedEdit = value
  }

  async function load(approved = false) {
    cancelRead()
    const token = readToken
    const path = diskPath
    const location = io
    loading = true
    error = null
    readBlocked = false
    largeFileSize = null
    try {
      if (isUntitled || isBinary) {
        applyRead(token, '')
      } else if (snapshot) {
        applyRead(token, await backend.git.showFile(folderPath, snapshot.gitRef, snapshot.filePath))
      } else if (path && location) {
        const retained = retainedTextModelBase(path)
        if (retained !== null) {
          applyRead(token, retained)
          return
        }
        const priorBase = getTextDiskBase(path)
        const file = await readDisk(token, location.folderPath, location.filePath, approved || streamed)
        if (!file || token !== readToken) return
        // Another presentation can begin editing or save while this read is in flight.
        const currentBase = getTextDiskBase(path)
        const dirtyBase = retainedTextModelBase(path)
        const newerBase = currentBase !== priorBase ? currentBase?.value : undefined
        if (dirtyBase !== null || newerBase !== undefined) {
          applyRead(token, dirtyBase ?? newerBase ?? file.content)
          return
        }
        applyRead(token, file.content)
        if (!streamed) markTextSurfaceSaved(path, file.content, file.version, true)
      }
    } catch (e) {
      if (token !== readToken) return
      readBlocked = true
      error = getErrorMessage(e)
    } finally {
      if (token === readToken) loading = false
    }
  }

  let lintDiagnostics = $state<{ message: string; line: number; column: number }[]>([])

  async function save() {
    // Re-entry guard: Ctrl+S held down or clicked twice could fire two
    // concurrent writes. The second would race the first's state
    // updates and could flip `dirty` back to true against stale state.
    if (saving) return
    if (!dirty || isReadonly) return

    // Untitled buffers: prompt for a path via the OS save dialog before
    // writing. On success we rebind the tab to the chosen path — the
    // filePath $effect below will re-run load(), which will read back
    // the just-written file and reconcile content == editContent,
    // flipping dirty=false naturally.
    let destination = target.kind === 'disk' ? target : null
    if (!destination) {
      const native = platform.native
      if (!native) {
        error = 'Save As is unavailable on this platform.'
        return
      }
      saving = true
      try {
        const chosen = await native.dialogs.saveAs({ title: 'Save file', defaultPath: folderPath })
        if (!chosen) {
          saving = false
          return
        }
        const rel = diskProjectRelative(folderPath, chosen)
        if (!rel) {
          error = 'File must be saved inside the folder.'
          saving = false
          return
        }
        destination = { kind: 'disk', path: chosen }
      } catch (e) {
        error = getErrorMessage(e)
        saving = false
        return
      }
    }
    saving = true
    await persist(destination, editContent, diskBase?.version ?? null)
  }

  /**
   * The write itself. `expectedVersion` null overwrites unconditionally —
   * untitled save-as (the OS dialog already confirmed any replacement) and
   * the explicit overwrite out of the conflict prompt.
   */
  async function persist(destination: DiskTarget, savedContent: string, expectedVersion: string | null) {
    error = null
    try {
      if (isReadonly) {
        throw new Error('Cannot write read-only files.')
      }
      await writeTextRightTab(tabId, destination, async () => {
        if (isUntitled && retainedTextModelBase(destination.path) !== null) {
          throw new Error('An open editor has unsaved changes to this file.')
        }
        // Keep Save As within the project’s validated relative-path boundary.
        const relative = isUntitled ? diskProjectRelative(folderPath, destination.path) : null
        const location = relative ? { folderPath, filePath: relative } : diskLocation(destination.path)
        const version = await backend.files.write(location.folderPath, location.filePath, savedContent, expectedVersion)
        markTextSurfaceSaved(destination.path, savedContent, version, isUntitled)
        content = savedContent
      })
      if (isNix && projectFile && diskPath === destination.path) {
        if (await shouldUseLegacyNixLint(projectFile)) {
          await lintNix()
        } else {
          lintDiagnostics = []
        }
      }
    } catch (e) {
      const kind = saveFailureKind(e)
      if (kind) {
        // The file changed or vanished since we read it. Keep the buffer dirty
        // and hold the write until the user picks a resolution.
        conflict = { target: destination, content: savedContent, kind }
        return
      }
      error = getErrorMessage(e)
    } finally {
      saving = false
    }
  }

  /**
   * `conflict` = the on-disk version moved, `deleted` = the file is gone.
   * Both arrive as `{ kind }` from the backend and both are resolvable by
   * writing with a null expected version.
   */
  function saveFailureKind(value: unknown): 'conflict' | 'deleted' | null {
    if (typeof value !== 'object' || value === null || !('kind' in value)) return null
    const kind = (value as { kind?: unknown }).kind
    return kind === 'conflict' || kind === 'deleted' ? kind : null
  }

  /** Take the on-disk version, dropping the unsaved edits. */
  async function reloadFromDisk() {
    const path = diskPath
    const location = io
    const pending = conflict
    if (!path || !location || !pending) return
    cancelRead()
    const token = readToken
    error = null
    try {
      const file = await readDisk(token, location.folderPath, location.filePath)
      if (!file) {
        if (token === readToken && conflict === pending) conflict = null
        return
      }
      if (token !== readToken || conflict !== pending) return
      retainedDirtyPending = false
      applyRead(token, file.content)
      markTextSurfaceSaved(path, file.content, file.version, true)
      conflict = null
    } catch (e) {
      if (token !== readToken || conflict !== pending) return
      error = getErrorMessage(e)
      conflict = null
    }
  }

  /** Keep the editor's version, replacing whatever is on disk. */
  async function overwriteOnDisk() {
    const pending = conflict
    conflict = null
    if (!pending || saving) return
    saving = true
    await persist(pending.target, pending.content, null)
  }

  /**
   * An external change to this file. Clean buffers follow disk; dirty ones keep
   * their edits and the version they were based on, so the next save is
   * refused and the conflict prompt — not this reload — decides what wins.
   */
  async function reloadOnDiskChange() {
    const path = diskPath
    const location = io
    if (!path || !location) return
    // `saving` and `conflict` are the windows where a write already owns the
    // version; `retainedDirtyPending` means unsaved edits are still parked in
    // the retained Monaco model and have not reached `editContent` yet.
    if (loading || saving || dirty || retainedDirtyPending || conflict !== null) return
    cancelRead()
    const token = readToken
    try {
      const priorBase = getTextDiskBase(path)
      const file = await readDisk(token, location.folderPath, location.filePath, streamed, true)
      if (!file || token !== readToken) return
      if (saving || dirty || isTextSurfaceDirty(tabId) || conflict !== null || getTextDiskBase(path) !== priorBase)
        return
      if (file.version === priorBase?.version) return
      applyRead(token, file.content)
      if (!streamed) markTextSurfaceSaved(path, file.content, file.version, true)
    } catch (e) {
      // A delete or mid-write replace fails briefly and the next event re-reads;
      // only a failure that blocked the view needs explaining.
      if (token === readToken && readBlocked) error = getErrorMessage(e)
    }
  }

  // An open file follows disk. The watcher only reports directories this
  // window asked for, so register this file's own: the explorer's set covers
  // it only while the sidebar happens to render that directory.
  $effect(() => {
    const folder = folderPath
    const dir = io && projectFile !== null && !isBinary && mediaKindValue == null ? dirname(projectFile) : null
    if (dir == null) return
    const unwatch = watchFileDir(folder, dir)
    let disposed = false
    let unlisten: (() => void) | null = null
    void backend.files
      .onChanged((event) => {
        if (disposed) return
        if (event.folder_path !== folder || !event.dirs.includes(dir)) return
        void reloadOnDiskChange()
      })
      .then((stop) => {
        // Disposed before the subscription resolved: drop it immediately.
        if (disposed) stop()
        else unlisten = stop
      })
      .catch(() => {})
    return () => {
      disposed = true
      unlisten?.()
      unlisten = null
      unwatch()
    }
  })

  // A file outside the project has no explorer watch; it gets its own until the tab unmounts.
  $effect(() => {
    const location = io
    if (!location || projectFile !== null || isBinary || mediaKindValue) return
    if (!canObserveActiveWork(location.folderPath)) return
    const controller = new AbortController()
    const refresh = () => {
      if (controller.signal.aborted) return
      if (readBlocked && !largeFileSize && !loading) void load()
      else void reloadOnDiskChange()
    }
    void backend.files
      .watch(location.folderPath, location.filePath, controller.signal, refresh)
      .then(refresh)
      .catch(() => {
        /* A failed watch does not prevent editing the file. */
      })
    return () => controller.abort()
  })

  async function shouldUseLegacyNixLint(target: string): Promise<boolean> {
    try {
      const servers = await backend.lsp.listServers(folderPath)
      const hasConnectedNixLsp = servers.some(
        (entry) =>
          entry.config.enabled &&
          entry.server.status === 'connected' &&
          lspSelectorsMatch(entry.server.document_selectors, 'nix', target.slice(target.lastIndexOf('/') + 1))
      )

      return !hasConnectedNixLsp
    } catch (e) {
      console.warn('nix-lsp-status:', e)
      return true
    }
  }

  async function lintNix() {
    const target = projectFile
    if (target == null) return
    try {
      const diagnostics = await backend.nix.lint(folderPath, target)
      if (getRightTab(tabId) === tab) lintDiagnostics = diagnostics
    } catch (e) {
      console.warn('nix-lint:', e)
      if (getRightTab(tabId) === tab) lintDiagnostics = []
    }
  }

  function handleKeydown(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key === 's') {
      e.preventDefault()
      void save()
    }
  }

  function handleEditorChange(value: string) {
    retainedDirtyPending = false
    if (isReadonly || getRightTab(tabId) !== tab) return
    editContent = value
    // A pending preview open must see edits before its claim resolves, not after the next Svelte flush.
    setTextSurfaceDirty(tabId, dirty)
    if (tab.temporary && dirty && !promotedOnEdit) {
      promotedOnEdit = true
      const tab = getRightTab(tabId)
      // Keep the Monaco update isolated from the chrome update; the ID may be reused meanwhile.
      setTimeout(() => {
        if (tab && getRightTab(tab.id) === tab) promoteRightTab(tab.id)
      }, 0)
    }
  }

  $effect(() => {
    untrack(() => {
      streamed = diskPath !== null && isLargeTextFileApproved(tabId, diskPath)
      mode = isMarkdown ? 'split' : 'edit'
      void load()
    })
    return cancelRead
  })
</script>

{#snippet editor(wordWrap: boolean, onready?: (instance: editor.IStandaloneCodeEditor) => void | (() => void))}
  {#key language}
    <MonacoEditor
      {tabId}
      largeFile={streamed}
      value={editContent}
      {language}
      readonly={isReadonly}
      {wordWrap}
      onchange={handleEditorChange}
      {diskPath}
      filePath={projectFile}
      {folderPath}
      lspEnabled={!isReadonly && projectFile !== null}
      {gitDiffRevision}
      {onready}
    />
  {/key}
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="flex h-full flex-col overflow-hidden" onkeydown={handleKeydown}>
  <PanelHeader class="text-sm">
    {#snippet left()}
      <span class="truncate text-muted">
        {projectFile ?? diskPath ?? name}
        {#if snapshot?.refLabel}
          <span class="ml-1 text-accent">({snapshot.refLabel})</span>
        {/if}
        {#if isReadonly}
          <span class="ml-1 text-subtle">read-only</span>
        {/if}
        {#if isUntitled}
          <span class="ml-1 text-subtle">(unsaved)</span>
        {/if}
      </span>
    {/snippet}
    {#snippet right()}
      {#if isMarkdown && !isReadonly}
        <Tabs.Root
          value={mode}
          onValueChange={(v) => {
            mode = v as Mode
            if (v === 'split') {
              debouncedEdit = editContent
            }
          }}
        >
          <Tabs.List>
            <Tabs.Trigger value="edit">Edit</Tabs.Trigger>
            <Tabs.Trigger value="split">Split</Tabs.Trigger>
            <Tabs.Trigger value="preview">Preview</Tabs.Trigger>
          </Tabs.List>
        </Tabs.Root>
        <Button
          variant={syncScroll ? 'accent' : 'ghost'}
          size="xs"
          aria-pressed={syncScroll}
          disabled={mode !== 'split'}
          title="Sync relative scroll positions in Split view"
          onclick={() => (syncScroll = !syncScroll)}>Sync</Button
        >
      {/if}

      {#if dirty && (!isUntitled || platform.native)}
        {#if isMarkdown && !isReadonly}
          <Separator orientation="vertical" class="mx-0.5 h-4" />
        {/if}
        <Tooltip.Root>
          <Tooltip.Trigger onclick={save} disabled={saving}>
            {#snippet child({ props })}
              <Button variant="ghost" size="xs" {...props} disabled={saving}>
                {saving ? 'Saving...' : 'Save'}
              </Button>
            {/snippet}
          </Tooltip.Trigger>
          <Tooltip.Content>
            Save <kbd class="ml-2 font-mono text-xs text-subtle">Ctrl+S</kbd>
          </Tooltip.Content>
        </Tooltip.Root>
      {/if}
    {/snippet}
  </PanelHeader>

  {#if error}
    <div class="px-3 py-2 text-sm text-danger">{error}</div>
  {/if}
  {#if lintDiagnostics.length > 0}
    <div class="flex flex-col gap-0.5 px-3 py-1.5 text-xs text-warning">
      {#each lintDiagnostics as d}
        <span>Line {d.line}:{d.column} — {d.message}</span>
      {/each}
    </div>
  {/if}

  <!-- Content -->
  <div class="min-h-0 flex-1">
    {#if mediaKindValue && io}
      <MediaViewer {...io} kind={mediaKindValue} />
    {:else if loading || progress}
      <div class="flex flex-col items-start gap-2 px-4 py-3 text-sm text-muted">
        {#if progress}
          <span role="status">Reading {formatSize(progress.bytes)} of {formatSize(progress.total)}</span>
          <progress class="w-full accent-accent" value={progress.bytes} max={progress.total}></progress>
          <Button
            size="sm"
            onclick={() => {
              cancelRead()
              loading = false
              readBlocked = true
              error = 'File read cancelled.'
              void closeRightTabWithChecks(tabId)
            }}>Cancel</Button
          >
        {:else}
          <span>Loading&hellip;</span>
        {/if}
      </div>
    {:else if largeFileSize !== null}
      <div class="flex flex-col items-start gap-3 px-4 py-3 text-sm text-muted">
        <p>File is {formatSize(largeFileSize)}. Large files open read-only with language features disabled.</p>
        <Button size="sm" onclick={() => void load(true)}>Open Anyway (Read-Only)</Button>
      </div>
    {:else if readBlocked}
      <div class="px-4 py-3 text-sm text-muted">File not loaded.</div>
    {:else if isBinary}
      <div class="flex h-full items-center justify-center text-base text-subtle">
        Binary file &mdash; cannot display
      </div>
    {:else if isMarkdown && mode === 'preview'}
      <div class="h-full overflow-y-auto">
        <MarkdownRenderer
          source={previewSource}
          folderPath={markdownFolder}
          filePath={markdownFile}
          linkOwner={folderPath}
          documentPath={diskPath}
        />
      </div>
    {:else if isMarkdown && mode === 'split'}
      <Resizable.PaneGroup direction="horizontal">
        <Resizable.Pane defaultSize={50} minSize={20}>
          {@render editor(true, onSplitEditorReady)}
        </Resizable.Pane>
        <Resizable.Handle />
        <Resizable.Pane defaultSize={50} minSize={20}>
          <div bind:this={splitPreview} class="h-full overflow-y-auto border-l border-edge">
            <MarkdownRenderer
              source={previewSource}
              folderPath={markdownFolder}
              filePath={markdownFile}
              linkOwner={folderPath}
              documentPath={diskPath}
            />
          </div>
        </Resizable.Pane>
      </Resizable.PaneGroup>
    {:else}
      <!-- Full-bleed editor for code files or markdown in edit-only mode -->
      {@render editor(isMarkdown)}
    {/if}
  </div>
</div>

<Dialog.Root
  open={conflict !== null}
  onOpenChange={(open) => {
    // Dismissing keeps the buffer dirty; nothing is written either way.
    if (!open) conflict = null
  }}
>
  <Dialog.Content>
    {#if conflict}
      <Dialog.Header>
        <Dialog.Title>{conflict.kind === 'deleted' ? 'File Deleted on Disk' : 'File Changed on Disk'}</Dialog.Title>
        <Dialog.Description>
          <span class="font-mono text-fg">{textTargetName(conflict.target)}</span>
          {#if conflict.kind === 'deleted'}
            was deleted on disk after it was opened. Recreate writes the unsaved edits in this editor back to that path.
          {:else}
            changed on disk after it was opened. Reload discards the unsaved edits in this editor. Overwrite replaces
            the file on disk with them.
          {/if}
        </Dialog.Description>
      </Dialog.Header>
      <Dialog.Footer>
        <Button variant="outline" onclick={() => (conflict = null)}>Cancel</Button>
        {#if conflict.kind === 'deleted'}
          <Button onclick={() => void overwriteOnDisk()}>Recreate</Button>
        {:else}
          <Button onclick={() => void reloadFromDisk()}>Reload</Button>
          <Button variant="destructive" onclick={() => void overwriteOnDisk()}>Overwrite</Button>
        {/if}
      </Dialog.Footer>
    {/if}
  </Dialog.Content>
</Dialog.Root>
