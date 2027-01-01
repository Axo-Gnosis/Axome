<script lang="ts" generics="T extends { path: string }">
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import { FixedHeightVirtualList } from '$lib/components/ui/virtual-list'
  import { TreeIndentGuides, treeIndent } from '$lib/components/ui/tree-indent'
  import { flattenVisibleTree, type FileTreeNode, type FlatTreeRow } from '$lib/utils/fileTree'
  import { isTouch } from '$lib/utils/viewport.svelte'
  import { tick, untrack, type Snippet } from 'svelte'

  type NodeAttachment = (element: HTMLElement) => void | (() => void)
  const noopAttachment: NodeAttachment = () => () => {}

  // Single source of truth for the row's vertical extent. Drives both
  // the virtual list's positioning math and the `style:height` on each
  // row's outer div. Inner buttons inherit via `h-full`.
  const ROW_HEIGHT_PX = 22

  let {
    nodes,
    isCollapsed,
    isActive,
    scrollRequest,
    isDimmed,
    hasDirChanges,
    onToggleDir,
    onFileClick,
    onFileDblClick,
    onFileContextMenu,
    fileTrailing,
    rowActions,
    dndSourceAttachment,
    dndDirectoryAttachment,
    dndIsDropActive
  }: {
    nodes: FileTreeNode<T>[]
    isCollapsed: (node: FileTreeNode<T>) => boolean
    isActive?: (path: string) => boolean
    /** Scroll to this row each time a new request object arrives. */
    scrollRequest?: { path: string; seq: number } | null
    /**
     * Optional predicate driving the tree-filter "dim" effect. Returns
     * true for rows that should fade out because they don't match the
     * current filter query. Non-matching rows stay clickable so the
     * surrounding structure remains navigable — matching VSCode's
     * "Filter on Type" behavior rather than hiding non-matches.
     */
    isDimmed?: (node: FileTreeNode<T>) => boolean
    hasDirChanges?: (dirPath: string) => boolean
    onToggleDir: (path: string) => void
    onFileClick?: (node: FileTreeNode<T>) => void
    onFileDblClick?: (node: FileTreeNode<T>) => void
    onFileContextMenu?: (e: MouseEvent, node: FileTreeNode<T>) => void
    fileTrailing?: Snippet<[FileTreeNode<T>]>
    rowActions?: Snippet<[FileTreeNode<T>]>
    dndSourceAttachment?: (node: FileTreeNode<T>) => NodeAttachment | null
    dndDirectoryAttachment?: (node: FileTreeNode<T>) => NodeAttachment | null
    dndIsDropActive?: (path: string) => boolean
  } = $props()

  // Flatten the visible tree (skipping children of collapsed dirs) so a
  // virtualized renderer can position rows by index. Re-runs on
  // collapse/expand, which is O(n) and only fires on user interaction.
  let rows = $derived<FlatTreeRow<T>[]>(flattenVisibleTree(nodes, isCollapsed))
  let list: { scrollToIndex(index: number): void } | undefined = $state()

  // Mount only the controls that can be seen or tabbed into, not three
  // tooltip trees per visible file every time we scroll or change project.
  let hovered = $state<string | null>(null)
  let focused = $state<string | null>(null)
  const touch = $derived(isTouch())

  function actionEvents(path: string) {
    if (!rowActions) return
    return {
      onpointerenter: () => (hovered = path),
      onpointerleave: () => (hovered = null),
      onfocusin: (event: FocusEvent) => {
        if (event.target instanceof Element && event.target.matches(':focus-visible')) focused = path
      },
      onfocusout: (event: FocusEvent) => {
        // Tab moves between siblings. Hiding the target during blur drops
        // keyboard focus on the body before the next focus event can fire.
        if (event.relatedTarget instanceof Node && (event.currentTarget as HTMLElement).contains(event.relatedTarget))
          return
        focused = null
      }
    }
  }

  $effect(() => {
    const request = scrollRequest
    const target = list
    if (!request || !target) return
    let cancelled = false
    // Wait for the new list's mount effect and spacer layout, not later row
    // changes: expanding an unrelated directory must never repeat a reveal.
    void tick().then(() => {
      if (cancelled) return
      untrack(() => {
        const index = rows.findIndex((row) => row.node.path === request.path)
        if (index >= 0) target.scrollToIndex(index)
      })
    })
    return () => {
      cancelled = true
    }
  })
</script>

{#snippet trailing(node: FileTreeNode<T>)}
  <div class="mr-2 ml-1 flex shrink-0 items-center justify-end">
    {#if rowActions && (touch || hovered === node.path || focused === node.path)}
      <div class="flex items-center gap-0.5">
        {@render rowActions(node)}
      </div>
    {:else if node.type === 'directory'}
      {#if hasDirChanges?.(node.path)}
        <span class="size-1.5 shrink-0 rounded-full bg-accent"></span>
      {/if}
    {:else if fileTrailing}
      <div>{@render fileTrailing(node)}</div>
    {/if}
  </div>
{/snippet}

{#snippet directoryRow(node: FileTreeNode<T>, depth: number)}
  {@const sourceAttachment = dndSourceAttachment?.(node) ?? null}
  {@const targetAttachment = dndDirectoryAttachment?.(node) ?? null}
  {@const dropActive = dndIsDropActive?.(node.path) ?? false}
  {@const active = isActive?.(node.path) ?? false}
  {@const dimmed = isDimmed?.(node) ?? false}
  <div
    class="relative flex w-full items-center text-sm transition-opacity {dropActive
      ? 'bg-accent/15 text-bright'
      : active
        ? 'bg-accent/10 text-bright'
        : 'text-muted hover:bg-surface'} {dimmed ? 'opacity-30' : ''}"
    style:height="{ROW_HEIGHT_PX}px"
    role="presentation"
    {@attach targetAttachment ?? noopAttachment}
    {...actionEvents(node.path)}
    oncontextmenu={(e) => onFileContextMenu?.(e, node)}
  >
    <button
      class="relative flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1 border-none bg-transparent py-0.5 text-left text-inherit focus-visible:shadow-focus-ring focus-visible:outline-none"
      style:padding-left={treeIndent(depth)}
      draggable={sourceAttachment !== null}
      {@attach sourceAttachment ?? noopAttachment}
      onclick={() => onToggleDir(node.path)}
    >
      <TreeIndentGuides {depth} />
      <FileIcon filename={node.name} folder expanded={!isCollapsed(node)} size={15} />
      <span class="truncate">{node.name}</span>
    </button>
    {#if rowActions || hasDirChanges?.(node.path)}
      {@render trailing(node)}
    {/if}
  </div>
{/snippet}

{#snippet fileRow(node: FileTreeNode<T>, depth: number)}
  {@const sourceAttachment = dndSourceAttachment?.(node) ?? null}
  {@const active = node.change ? (isActive?.(node.change.path) ?? false) : false}
  {@const dimmed = isDimmed?.(node) ?? false}
  <div
    class="relative flex w-full items-center text-sm transition-opacity {active
      ? 'bg-accent/10 text-bright'
      : 'text-fg hover:bg-surface'} {dimmed ? 'opacity-30' : ''}"
    style:height="{ROW_HEIGHT_PX}px"
    role="presentation"
    {...actionEvents(node.path)}
    oncontextmenu={(e) => onFileContextMenu?.(e, node)}
  >
    <button
      class="relative flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1.5 border-none bg-transparent py-0.5 text-left text-inherit focus-visible:shadow-focus-ring focus-visible:outline-none"
      style:padding-left={treeIndent(depth)}
      draggable={sourceAttachment !== null}
      {@attach sourceAttachment ?? noopAttachment}
      onclick={() => onFileClick?.(node)}
      ondblclick={() => onFileDblClick?.(node)}
    >
      <TreeIndentGuides {depth} />
      <FileIcon filename={node.path} size={15} />
      <span class="min-w-0 flex-1 truncate">{node.name}</span>
    </button>
    {#if fileTrailing || rowActions}
      {@render trailing(node)}
    {/if}
  </div>
{/snippet}

{#snippet renderRow(row: FlatTreeRow<T>, _index: number)}
  {#if row.node.type === 'directory'}
    {@render directoryRow(row.node, row.depth)}
  {:else if row.node.change}
    {@render fileRow(row.node, row.depth)}
  {/if}
{/snippet}

<FixedHeightVirtualList
  bind:this={list}
  items={rows}
  rowHeight={ROW_HEIGHT_PX}
  row={renderRow}
  key={(row) => row.node.path}
/>
