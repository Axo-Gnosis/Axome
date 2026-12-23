<!--
  @component
  Multi-file diff: one virtualized scroller for every file, with Axome's header per file. The view
  supplies the file list and a `source` for bodies; a refresh re-renders only the files whose body
  changed, so scroll position, collapse state and expanded context survive working-tree updates.
-->

<script lang="ts">
  import { getAbortSignal, getAllContexts, mount, unmount, untrack } from 'svelte'
  import { SvelteMap } from 'svelte/reactivity'
  import {
    CodeView,
    parseDiffFromFile,
    type AnnotationSide,
    type CodeViewItem,
    type FileDiffMetadata
  } from '@pierre/diffs'
  import PanelHeader from '$lib/components/layout/PanelHeader.svelte'
  import { Button } from '$lib/components/ui/button'
  import {
    diffLineChangesForAction,
    runDiffGitLineAction,
    titleForDiffGitLineAction,
    type DiffGitLineAction
  } from '$lib/features/git/diffLineActions'
  import { applyLineChanges, lineChangesFromHunks, type LineChange } from '$lib/features/git/lineChanges'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { AXOME_THEME_NAME } from '$lib/features/editor/renderers/monaco/core/monacoTheme'
  import { CODE_LINE_HEIGHT, getCodeFontFamily, getCodeFontSize } from '$lib/features/settings/state/typography.svelte'
  import DiffControls from '$lib/features/workbench/surfaces/diff/DiffControls.svelte'
  import DiffGutterActions from '$lib/features/workbench/surfaces/diff/DiffGutterActions.svelte'
  import DiffStackHeader, {
    type DiffStackHeaderView
  } from '$lib/features/workbench/surfaces/diff/DiffStackHeader.svelte'
  import {
    isDiffSideBySide,
    isDiffWrapped,
    setDiffSideBySide,
    setDiffWrapped
  } from '$lib/features/workbench/surfaces/diff/diffPrefs.svelte'
  import { acquireDiffHighlighter } from '$lib/features/workbench/surfaces/diff/diffHighlight'
  import { contentsBody, type DiffBody, type DiffStackSource } from '$lib/features/workbench/surfaces/diff/diffSource'
  import type { FileDiff } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'

  let {
    files,
    source,
    refreshKey = '',
    loading = false,
    initialFile = null,
    scrollNonce = 0,
    label = '',
    folderPath,
    sessionId = null,
    workingStaged = null,
    commitHash = null,
    stashIndex = null
  }: {
    files: FileDiff[]
    source: DiffStackSource
    /** Changes when bodies may be stale; the file list itself is always watched. */
    refreshKey?: string
    /** The file list is still loading. */
    loading?: boolean
    initialFile?: string | null
    scrollNonce?: number
    label?: string
    folderPath?: string
    sessionId?: string | null
    /** Set for the Staged / Changes views: enables the gutter's stage, unstage and revert actions. */
    workingStaged?: boolean | null
    commitHash?: string | null
    stashIndex?: number | null
  } = $props()

  type HoveredRow = () => { lineNumber: number; side?: AnnotationSide } | undefined
  interface Mounted {
    element: HTMLElement
    destroy: () => void
  }
  interface Row {
    /** Reactive: the mounted header reads it. */
    view: DiffStackHeaderView
    /** Identity of the rendered body; an unchanged one keeps `item`, and with it loaded context. */
    signature: string
    item: CodeViewItem<undefined> & { type: 'diff' }
    header?: Mounted
    gutter?: Mounted & { getHoveredRow: HoveredRow }
  }

  const HEADER_HEIGHT = 28
  const SEPARATOR_HEIGHT = 24
  const UNSAFE_CSS = `
[data-separator=line-info-basic]{height:${SEPARATOR_HEIGHT}px}
[data-column-number]:is([data-line-type=context],[data-line-type=context-expanded]) [data-gutter-utility-slot]{display:none}
`

  // Diff chrome on Axome tokens, at the washes the editor theme uses: 8% line, 12% gutter, 22% inline.
  const wash = (token: string, percent: number) => `color-mix(in srgb, var(--color-${token}) ${percent}%, transparent)`
  const chrome: Record<string, string> = {
    '--diffs-header-font-family': 'var(--font-sans)',
    // No padding around a file's code: rows butt against the header and the next file.
    '--diffs-gap-block': '0px',
    '--diffs-bg-context-override': 'var(--color-ground)',
    '--diffs-bg-context-gutter-override': 'var(--color-ground)',
    '--diffs-bg-separator-override': 'var(--color-surface)',
    '--diffs-bg-buffer-override': wash('edge', 40),
    '--diffs-fg-number-override': 'var(--color-subtle)',
    '--diffs-addition-color-override': 'var(--color-success)',
    '--diffs-deletion-color-override': 'var(--color-danger)',
    '--diffs-modified-color-override': 'var(--color-accent)',
    '--diffs-bg-addition-override': wash('success', 8),
    '--diffs-bg-deletion-override': wash('danger', 8),
    '--diffs-bg-addition-number-override': wash('success', 12),
    '--diffs-bg-deletion-number-override': wash('danger', 12),
    '--diffs-bg-addition-emphasis-override': wash('success', 22),
    '--diffs-bg-deletion-emphasis-override': wash('danger', 22),
    '--diffs-search-panel-bg': 'var(--color-raised)',
    '--diffs-search-panel-fg': 'var(--color-fg)',
    '--diffs-search-panel-modified': 'var(--color-accent)'
  }
  const NOTES = { binary: 'Binary file', too_large: 'Too large to show', missing: 'No diff available' }

  // Headers and gutter actions are mounted outside this component's tree; hand them its context
  // (tooltip provider).
  const contexts = getAllContexts()

  let root = $state<HTMLDivElement | null>(null)
  let viewer = $state.raw<CodeView | null>(null)
  const rows = new SvelteMap<string, Row>()
  let order: string[] = []
  let syncing = false
  let syncAgain = false
  let lastReveal = ''

  let bodiesLoaded = $state(false)
  /** Why the first load failed; later failures toast and keep the rows on screen. */
  let loadError = $state<string | null>(null)
  const sideBySide = $derived(isDiffSideBySide())
  const wrap = $derived(isDiffWrapped())
  const anyExpanded = $derived([...rows.values()].some((row) => !row.view.collapsed))
  const fontSize = $derived(getCodeFontSize())
  const lineHeight = $derived(Math.round(fontSize * CODE_LINE_HEIGHT))
  const totalAdditions = $derived(files.reduce((sum, file) => sum + (file.additions ?? 0), 0))
  const totalDeletions = $derived(files.reduce((sum, file) => sum + (file.deletions ?? 0), 0))
  /** Sizes the renderer lays out with before measuring; they must match the CSS above and the header. */
  const metrics = () => ({
    lineHeight,
    diffHeaderHeight: HEADER_HEIGHT,
    hunkSeparatorHeight: SEPARATOR_HEIGHT,
    spacing: 0
  })

  function signatureOf(body: DiffBody): string {
    if (body.kind === 'patch') return `p${body.patch}`
    if (body.kind === 'contents') return `c${body.oldContent}\0${body.newContent}`
    return `u${body.reason}`
  }

  function buildFileDiff(file: FileDiff, body: DiffBody): FileDiffMetadata {
    if (body.kind === 'patch') return body.fileDiff
    // An unavailable body renders as an empty diff; the header carries the reason.
    const [oldContent, newContent] = body.kind === 'contents' ? [body.oldContent, body.newContent] : ['', '']
    return parseDiffFromFile(
      { name: file.oldPath ?? file.path, contents: oldContent },
      { name: file.path, contents: newContent }
    )
  }

  /** Reload bodies and reconcile: one run at a time, and a request during a run queues exactly one more. */
  async function sync() {
    if (syncing) {
      syncAgain = true
      return
    }
    syncing = true
    try {
      do {
        syncAgain = false
        await syncOnce()
      } while (syncAgain)
    } finally {
      syncing = false
    }
  }

  async function syncOnce() {
    const current = viewer
    const list = files
    if (!current) return
    loadError = null
    let bodies: Map<string, DiffBody>
    try {
      bodies = await source.loadBodies(list)
    } catch (error) {
      if (viewer !== current) return
      if (bodiesLoaded) notify.error('Load diff failed', getErrorMessage(error))
      else loadError = getErrorMessage(error)
      return
    }
    if (viewer !== current) return

    const changed: Row[] = []
    for (const file of list) {
      const body = bodies.get(file.path) ?? { kind: 'unavailable', reason: 'missing' }
      const signature = signatureOf(body)
      const previous = rows.get(file.path)
      if (previous) previous.view.file = file
      if (previous?.signature === signature) continue
      const view = previous?.view ?? createView(file)
      view.note = body.kind === 'unavailable' ? NOTES[body.reason] : null
      const row: Row = {
        view,
        signature,
        header: previous?.header,
        gutter: previous?.gutter,
        item: {
          id: file.path,
          type: 'diff',
          fileDiff: buildFileDiff(file, body),
          version: (previous?.item.version ?? 0) + 1,
          collapsed: view.collapsed
        }
      }
      rows.set(file.path, row)
      changed.push(row)
    }
    const listed = new Set(list.map((file) => file.path))
    for (const [path, row] of rows) {
      if (listed.has(path)) continue
      destroyRow(row)
      rows.delete(path)
    }

    const nextOrder = list.map((file) => file.path)
    if (nextOrder.length === order.length && nextOrder.every((path, index) => path === order[index])) {
      for (const row of changed) current.updateItem(row.item)
    } else {
      current.setItems(nextOrder.map((path) => rows.get(path)!.item))
    }
    order = nextOrder
    current.render()
    bodiesLoaded = true
    reveal()
  }

  function createView(file: FileDiff): DiffStackHeaderView {
    const view = $state({ file, collapsed: false, note: null })
    return view
  }

  function destroyRow(row: Row) {
    row.header?.destroy()
    row.gutter?.destroy()
  }

  // Headers stay mounted while their file is listed: the renderer reports no release of a row's
  // DOM. The cost is one small component per file.
  function headerFor(path: string): HTMLElement | undefined {
    const row = rows.get(path)
    if (!row) return undefined
    if (!row.header) {
      const element = document.createElement('div')
      const header = mount(DiffStackHeader, {
        target: element,
        context: contexts,
        props: { view: row.view, onToggle: toggleCollapsed, folderPath, sessionId, commitHash, stashIndex }
      })
      row.header = { element, destroy: () => void unmount(header) }
    }
    return row.header.element
  }

  /** One gutter per file, like the header; the renderer asks again with a fresh hover getter after re-creating the file's DOM. */
  function gutterFor(path: string, getHoveredRow: HoveredRow): HTMLElement | undefined {
    const row = rows.get(path)
    if (!row) return undefined
    if (row.gutter) {
      row.gutter.getHoveredRow = getHoveredRow
      return row.gutter.element
    }
    const element = document.createElement('div')
    const actions = mount(DiffGutterActions, {
      target: element,
      context: contexts,
      props: {
        staged: workingStaged === true,
        onAction: (action: DiffGitLineAction) => {
          const gutter = rows.get(path)?.gutter
          if (gutter) void runLineAction(path, action, gutter.getHoveredRow)
        }
      }
    })
    row.gutter = { element, getHoveredRow, destroy: () => void unmount(actions) }
    return element
  }

  function setCollapsed(row: Row, collapsed: boolean) {
    if (row.view.collapsed === collapsed) return
    row.view.collapsed = collapsed
    row.item = { ...row.item, collapsed, version: (row.item.version ?? 0) + 1 }
    viewer?.updateItem(row.item)
  }

  function toggleCollapsed(path: string) {
    const row = rows.get(path)
    if (!row) return
    setCollapsed(row, !row.view.collapsed)
  }

  function toggleAll() {
    const collapse = anyExpanded
    for (const row of rows.values()) setCollapsed(row, collapse)
  }

  /** Scroll to `initialFile` once per request, as soon as its row exists. */
  function reveal() {
    const key = initialFile ? `${scrollNonce}:${initialFile}` : ''
    const row = initialFile ? rows.get(initialFile) : undefined
    if (!viewer || !row || key === lastReveal) return
    lastReveal = key
    setCollapsed(row, false)
    viewer.scrollTo({ type: 'item', id: row.item.id, align: 'start' })
  }

  /** Both full sides of a file whose patch only carries its hunks. */
  async function loadFullFiles(path: string) {
    const file = rows.get(path)?.view.file
    const body = file ? contentsBody(await source.loadContents(file)) : null
    if (!file || body?.kind !== 'contents') throw new Error('File content is not available')
    return {
      oldFile: { name: file.oldPath ?? file.path, contents: body.oldContent },
      newFile: { name: file.path, contents: body.newContent }
    }
  }

  /** The changes a gutter action applies to: the dragged line selection, else the block under the pointer. */
  async function runLineAction(path: string, action: DiffGitLineAction, getHoveredRow: HoveredRow) {
    const row = rows.get(path)
    if (!row || !viewer || !folderPath) return
    const hovered = getHoveredRow()
    const selected = viewer.getSelectedLines()
    const selection = selected?.id === path ? selected.range : null
    const title = titleForDiffGitLineAction(action)
    try {
      const content = await source.loadContents(row.view.file)
      if (content.binary) throw new Error('File content is not available')
      const contents = { originalContent: content.oldContent ?? '', modifiedContent: content.newContent ?? '' }
      const changes = lineChangesFromHunks(row.item.fileDiff.hunks)
      // The hunks on screen must still turn the old side into the new one; otherwise their line
      // numbers belong to an older version of the file.
      if (applyLineChanges(contents.originalContent, contents.modifiedContent, changes) !== contents.modifiedContent) {
        notify.info('Diff is out of date', 'The file changed since this diff loaded. Try again.')
        void sync()
        return
      }
      // Revert rewrites the file with every change it keeps, so it takes the complement.
      const pick = (hit: (change: LineChange) => boolean) =>
        changes.filter((change) => hit(change) !== (action === 'revert'))
      const onOld = (from: number, to: number) => (change: LineChange) =>
        change.originalEndLineNumber !== 0 &&
        change.originalStartLineNumber <= to &&
        change.originalEndLineNumber >= from
      const onNew = (from: number, to: number) => (change: LineChange) =>
        change.modifiedEndLineNumber !== 0 &&
        change.modifiedStartLineNumber <= to &&
        change.modifiedEndLineNumber >= from

      let picked: LineChange[]
      if (selection) {
        const from = Math.min(selection.start, selection.end)
        const to = Math.max(selection.start, selection.end)
        const side = selection.side ?? 'additions'
        if ((selection.endSide ?? side) !== side) {
          // ponytail: mixed-side selections are rejected; resolve per side if this comes up in use
          notify.info('Select lines on one side', 'Drag over added lines or over removed lines, not both.')
          return
        }
        picked =
          side === 'additions'
            ? diffLineChangesForAction(
                action,
                changes,
                [{ startLineNumber: from, endLineNumber: to }],
                contents.modifiedContent.split(/\r\n|\r|\n/).length,
                contents
              )
            : // Removed lines have no line of their own in the new file: whole blocks only.
              pick(onOld(from, to))
      } else {
        if (!hovered) return
        const at = hovered.lineNumber
        const block = changes.find(hovered.side === 'deletions' ? onOld(at, at) : onNew(at, at))
        if (!block) return
        picked = pick((change) => change === block)
      }
      await runDiffGitLineAction({ folderPath, filePath: path, status: row.view.file.status }, contents, action, picked)
      viewer?.clearSelectedLines()
    } catch (error) {
      notify.error(`${title} failed`, getErrorMessage(error))
    }
  }

  $effect(() => {
    const element = root
    if (!element) return
    const signal = getAbortSignal()
    let created: CodeView | null = null
    const actions = untrack(() => workingStaged !== null)
    void acquireDiffHighlighter(
      signal,
      untrack(() => folderPath)
    ).then((pool) => {
      if (!pool || signal.aborted) return
      created = new CodeView(
        {
          theme: AXOME_THEME_NAME,
          themeType: 'dark',
          diffStyle: untrack(() => sideBySide) ? 'split' : 'unified',
          overflow: untrack(() => wrap) ? 'wrap' : 'scroll',
          diffIndicators: 'classic',
          hunkSeparators: 'line-info-basic',
          unsafeCSS: UNSAFE_CSS,
          stickyHeaders: true,
          layout: { paddingTop: 0, paddingBottom: 0, gap: 0 },
          itemMetrics: untrack(metrics),
          loadDiffFiles: (fileDiff: FileDiffMetadata) => loadFullFiles(fileDiff.name),
          renderCustomHeader: (_diff: unknown, context: { item: { id: string } }) => headerFor(context.item.id),
          enableGutterUtility: actions,
          enableLineSelection: actions,
          renderGutterUtility: actions
            ? (getHoveredRow: HoveredRow, context: { item: { id: string } }) =>
                gutterFor(context.item.id, getHoveredRow)
            : undefined,
          // Find expands a collapsed file it lands in; keep our copy of the item in step.
          onItemCollapsedChange: (_item, next) => {
            const row = rows.get(next.id)
            if (!row || next.type !== 'diff') return
            row.item = next
            row.view.collapsed = next.collapsed ?? false
          }
        },
        pool
      )
      created.setup(element)
      viewer = created
    })
    return () => {
      created?.cleanUp()
      viewer = null
      for (const row of rows.values()) destroyRow(row)
      rows.clear()
      order = []
      lastReveal = ''
      bodiesLoaded = false
      loadError = null
    }
  })

  // A string, so a recomputed but equal list (every summary poll makes one) does not reload.
  const listKey = $derived(
    files.map((file) => `${file.path}:${file.oldPath}:${file.status}:${file.additions}:${file.deletions}`).join('\0')
  )

  $effect(() => {
    void listKey
    void source
    void refreshKey
    if (viewer) void untrack(sync)
  })

  $effect(() => {
    void initialFile
    void scrollNonce
    if (viewer) untrack(reveal)
  })

  $effect(() => {
    const diffStyle = sideBySide ? 'split' : 'unified'
    const overflow = wrap ? 'wrap' : 'scroll'
    const itemMetrics = metrics()
    const current = viewer
    if (!current) return
    // Rendering reads `rows` from the header and gutter callbacks; that must not subscribe this effect.
    untrack(() => {
      current.setOptions({ ...current.options, diffStyle, overflow, itemMetrics })
      current.render()
    })
  })
</script>

{#if files.length === 0 && !loading}
  <div class="flex h-full items-center justify-center text-base text-subtle">No changes.</div>
{:else}
  <PanelHeader class="text-sm">
    {#snippet left()}
      {#if label}
        <span class="font-semibold text-fg">{label}</span>
      {/if}
      <span class="text-muted">{files.length} file{files.length !== 1 ? 's' : ''}</span>
      {#if totalAdditions > 0}
        <span class="font-mono text-success">+{totalAdditions}</span>
      {/if}
      {#if totalDeletions > 0}
        <span class="font-mono text-danger">-{totalDeletions}</span>
      {/if}
    {/snippet}
    {#snippet right()}
      <DiffControls
        bind:sideBySide={isDiffSideBySide, setDiffSideBySide}
        bind:wrap={isDiffWrapped, setDiffWrapped}
        {anyExpanded}
        onToggleAll={toggleAll}
      />
    {/snippet}
  </PanelHeader>

  <div class="relative min-h-0 flex-1">
    <div
      bind:this={root}
      class="absolute inset-0 overflow-y-auto bg-ground"
      style={Object.entries(chrome)
        .map(([name, value]) => `${name}:${value}`)
        .join(';')}
      style:--diffs-font-family={getCodeFontFamily()}
      style:--diffs-font-size="{fontSize}px"
      style:--diffs-line-height="{lineHeight}px"
    ></div>
    {#if loadError && !loading}
      <div class="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-ground text-base">
        <span class="text-danger">{loadError}</span>
        <Button onclick={() => void sync()}>Retry</Button>
      </div>
    {:else if loading || !bodiesLoaded}
      <div class="absolute inset-0 flex items-center justify-center bg-ground text-base text-subtle">Loading diff…</div>
    {/if}
  </div>
{/if}
