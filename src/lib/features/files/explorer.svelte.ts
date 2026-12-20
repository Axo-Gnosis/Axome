import { backend } from '$lib/api/backend'
import type { ExplorerDirEntry } from '$lib/types/backend'
import type { FileTreeNode } from '$lib/utils/fileTree'
import { isEqualOrParent } from '$lib/utils/paths'
import { platform } from '$lib/platform'
import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { markProjectFilesStale } from '$lib/features/files/projectFiles.svelte'
import { createReadQueue } from '$lib/state/readQueue'

// Lazy explorer tree state, one record per open folder.
//
// The backend resolves a single directory per call, so opening a folder reads
// only its root and each expand reads exactly one more directory — no listing
// is ever capped. Freshness comes from a backend watcher over exactly the
// directories rendered here, plus a refresh on window focus for the events
// Linux drops.

export type ExplorerNode = FileTreeNode<{ path: string }>
export type ExplorerReveal = { path: string; seq: number; activation: number }

export type FolderTree = {
  /** Directory path ('' = project root) -> its listing. */
  children: SvelteMap<string, ExplorerDirEntry[]>
  expanded: SvelteSet<string>
  showHidden: boolean
  filterQuery: string
  error: string | null
}

/** Coalesces the watch-set update that follows a burst of listings. */
const WATCH_SYNC_DELAY_MS = 100

const folders = new SvelteMap<string, FolderTree>()
const reveals = new SvelteMap<string, ExplorerReveal>()
let revealSeq = 0

export function nextRevealSeq(): number {
  return ++revealSeq
}

export function getExplorerReveal(folderPath: string): ExplorerReveal | null {
  return reveals.get(folderPath) ?? null
}
const reads = new WeakMap<FolderTree, Map<string, ReturnType<typeof createReadQueue>>>()
const watchTimers = new Map<string, ReturnType<typeof setTimeout>>()
/** Last directory set handed to the backend watcher, per folder. */
const watchedSignatures = new Map<string, string>()
/** Directories other surfaces need watched — an open editor's own directory,
 * which the explorer may not render. The backend keys watch requests by window
 * label, so every requester in this window folds into one set. Refcounted:
 * two editors in one directory must not unwatch each other. */
const extraWatchDirs = new Map<string, Map<string, number>>()

/**
 * Read-only view of a folder's tree state. Returns a shared empty record for
 * folders nothing has loaded yet, because this runs inside `$derived` and
 * creating state there would be a mutation during derivation. Reads still
 * register on the map key, so the first `loadDir` re-runs the derivation.
 */
export function getFolderTree(folderPath: string): FolderTree {
  return folders.get(folderPath) ?? EMPTY_TREE
}

/** Never mutated; writers go through `folderTreeFor`. */
const EMPTY_TREE: FolderTree = {
  children: new SvelteMap(),
  expanded: new SvelteSet(),
  showHidden: false,
  filterQuery: '',
  error: null
}

function folderTreeFor(folderPath: string): FolderTree {
  const existing = folders.get(folderPath)
  if (existing) return existing

  const tree: FolderTree = $state({
    children: new SvelteMap<string, ExplorerDirEntry[]>(),
    expanded: new SvelteSet<string>(),
    showHidden: false,
    filterQuery: '',
    error: null
  })
  folders.set(folderPath, tree)
  return tree
}

/** Tree nodes for the loaded portion of the folder, in backend sort order. */
export function nodesFor(folderPath: string): ExplorerNode[] {
  const tree = getFolderTree(folderPath)
  // `index` is depth-first and parent-before-child, the order `FileTreeNode`
  // requires; it is handed out here rather than by `buildFileTree` because
  // these rows come straight from the backend listings.
  let next = 0
  const childNodes = (dirPath: string): ExplorerNode[] =>
    (tree.children.get(dirPath) ?? []).map((entry) => {
      const index = next++
      return {
        name: entry.name,
        path: entry.path,
        type: entry.is_dir ? ('directory' as const) : ('file' as const),
        index,
        lowerName: entry.name.toLowerCase(),
        children: entry.is_dir ? childNodes(entry.path) : [],
        change: entry.is_dir ? undefined : { path: entry.path }
      }
    })
  return childNodes('')
}

/** Paths the explorer should render as second-class: git-ignored or excluded. */
export function dimmedPathsFor(folderPath: string): Set<string> {
  const dimmed = new Set<string>()
  for (const entries of getFolderTree(folderPath).children.values()) {
    for (const entry of entries) {
      if (entry.ignored || entry.excluded) dimmed.add(entry.path)
    }
  }
  return dimmed
}

export function isExpanded(folderPath: string, dirPath: string): boolean {
  return getFolderTree(folderPath).expanded.has(dirPath)
}

/** One active and one trailing read per listing, even during a checkout. */
export function loadDir(folderPath: string, dirPath: string, force = false): Promise<void> {
  const tree = folderTreeFor(folderPath)
  let queues = reads.get(tree)
  if (!queues) {
    queues = new Map()
    reads.set(tree, queues)
  }
  let queue = queues.get(dirPath)
  if (!force && !queue?.busy && tree.children.has(dirPath)) return Promise.resolve()
  if (!queue) {
    queue = createReadQueue(() => readListing(tree, folderPath, dirPath))
    queues.set(dirPath, queue)
  }
  return force ? queue.refresh() : queue.load()
}

async function readListing(tree: FolderTree, folderPath: string, dirPath: string): Promise<void> {
  // Never issue a queued read against a released folder, or publish into a reopened one.
  if (folders.get(folderPath) !== tree) return
  const hidden = tree.showHidden
  try {
    const entries = await backend.files.readDir(folderPath, dirPath, hidden)
    if (folders.get(folderPath) !== tree || hidden !== tree.showHidden) return
    const current = tree.children.get(dirPath)
    if (!current || !sameListing(current, entries)) tree.children.set(dirPath, entries)
    if (!dirPath) tree.error = null
    scheduleWatchSync(folderPath)
  } catch (e) {
    if (folders.get(folderPath) !== tree || hidden !== tree.showHidden) return
    const message = e instanceof Error ? e.message : String(e)
    if (!dirPath) tree.error = message
    else {
      tree.children.delete(dirPath)
      console.warn(`Failed to read ${dirPath}:`, message)
    }
  }
}

function sameListing(a: ExplorerDirEntry[], b: ExplorerDirEntry[]): boolean {
  if (a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    const x = a[i]
    const y = b[i]
    if (
      x.path !== y.path ||
      x.name !== y.name ||
      x.is_dir !== y.is_dir ||
      x.ignored !== y.ignored ||
      x.excluded !== y.excluded ||
      x.hops.length !== y.hops.length ||
      x.hops.some((hop, j) => hop !== y.hops[j])
    ) {
      return false
    }
  }
  return true
}

/**
 * Mark a collapsed directory expanded and load it. A cached listing may
 * predate the collapse, and nothing watched or refreshed it while it was
 * hidden, so it is re-read rather than trusted.
 */
function openDir(tree: FolderTree, folderPath: string, dirPath: string): Promise<void> {
  tree.expanded.add(dirPath)
  return loadDir(folderPath, dirPath, tree.children.has(dirPath))
}

export function expandDir(folderPath: string, dirPath: string): void {
  const tree = folderTreeFor(folderPath)
  if (tree.expanded.has(dirPath)) return
  void openDir(tree, folderPath, dirPath)
}

export function toggleDir(folderPath: string, dirPath: string): void {
  const tree = folderTreeFor(folderPath)
  if (tree.expanded.has(dirPath)) {
    tree.expanded.delete(dirPath)
    scheduleWatchSync(folderPath)
    return
  }
  void openDir(tree, folderPath, dirPath)
}

/**
 * Expand and load every ancestor of `filePath` so the active file is visible.
 * Compacted rows span several segments, so ancestors are matched by path
 * prefix rather than by walking segments. Stops silently when a step is
 * missing, which is what happens for a file under an excluded directory.
 */
export async function revealPath(folderPath: string, filePath: string): Promise<void> {
  const tree = folderTreeFor(folderPath)
  await loadDir(folderPath, '')

  let dirPath = ''
  while (folders.get(folderPath) === tree) {
    const next = tree.children.get(dirPath)?.find((entry) => entry.is_dir && isEqualOrParent(entry.path, filePath))
    if (!next) return
    await (tree.expanded.has(next.path) ? loadDir(folderPath, next.path) : openDir(tree, folderPath, next.path))
    dirPath = next.path
  }
}

/** Expand to path, then highlight and scroll to it until the active tab next changes. */
export async function revealInExplorer(folderPath: string, path: string, activation: number): Promise<void> {
  setExplorerFilter(folderPath, '')
  const tree = getFolderTree(folderPath)
  await revealPath(folderPath, path)
  if (folders.get(folderPath) === tree) reveals.set(folderPath, { path, seq: nextRevealSeq(), activation })
}

export function setExplorerFilter(folderPath: string, query: string): void {
  folderTreeFor(folderPath).filterQuery = query
}

export function setShowHidden(folderPath: string, showHidden: boolean): void {
  const tree = folderTreeFor(folderPath)
  if (tree.showHidden === showHidden) return
  tree.showHidden = showHidden
  // Include pending listings even if their first response hasn't arrived yet.
  void refreshFolderTree(folderPath)
}

/**
 * Re-read this folder's listings. `expandedOnly` skips the cached listings of
 * collapsed directories, which `openDir` shows from cache and re-reads on expand; a
 * change to what a listing contains (hidden files, settings) re-reads all.
 */
export function refreshFolderTree(folderPath: string, expandedOnly = false): Promise<void> {
  const tree = folders.get(folderPath)
  if (!tree) return Promise.resolve()
  const dirs = expandedOnly
    ? ['', ...tree.expanded].filter((dir) => tree.children.has(dir))
    : [...(reads.get(tree)?.keys() ?? [])]
  return Promise.all(dirs.map((dir) => loadDir(folderPath, dir, true))).then(() => undefined)
}

/**
 * Re-read just these listings; unloaded directories need no work. A directory
 * swallowed by a compacted row is not a listing of its own, so its change is
 * routed to the listing holding that row — re-reading it is what splits the
 * row apart.
 */
export function invalidateDirs(folderPath: string, dirs: string[]): Promise<void> {
  const tree = folders.get(folderPath)
  if (!tree) return Promise.resolve()
  const owners = hopOwners(tree)
  const listings = new Set<string>()
  for (const dir of dirs) {
    if (tree.children.has(dir)) listings.add(dir)
    const owner = owners.get(dir)
    if (owner !== undefined) listings.add(owner)
  }
  return Promise.all([...listings].map((dir) => loadDir(folderPath, dir, true))).then(() => undefined)
}

/** Each directory a compacted row swallowed -> the listing that row lives in. */
function hopOwners(tree: FolderTree): Map<string, string> {
  const owners = new Map<string, string>()
  for (const [listing, entries] of tree.children) {
    for (const entry of entries) {
      for (const hop of entry.hops) owners.set(hop, listing)
    }
  }
  return owners
}

/** The root is the only listing visible on a fresh mount. Don't retain
 * hidden-file results, filters, expansion state or stale directory watches. */
export function snapshotFileTree(folderPath: string): ExplorerDirEntry[] | undefined {
  const tree = folders.get(folderPath)
  if (tree && !tree.showHidden && !tree.error && !reads.get(tree)?.get('')?.busy) return tree.children.get('')
}

export function warmFileTree(folderPath: string, root?: ExplorerDirEntry[]): void {
  ensureFileTreeListeners()
  const tree = folderTreeFor(folderPath)
  if (root && !tree.showHidden && !tree.children.has('')) tree.children.set('', root)
  void loadDir(folderPath, '', !!root)
}

export function releaseFileTree(folderPath: string): void {
  clearTimeout(watchTimers.get(folderPath))
  watchTimers.delete(folderPath)
  watchedSignatures.delete(folderPath)
  extraWatchDirs.delete(folderPath)
  folders.delete(folderPath)
  reveals.delete(folderPath)
}

/**
 * Keep `dir` in this window's watch set until the returned disposer runs, even
 * when the explorer renders nothing from it. Open editors use this so their
 * file's directory still reports external changes with the sidebar closed.
 */
export function watchFileDir(folderPath: string, dir: string): () => void {
  const dirs = extraWatchDirs.get(folderPath) ?? new Map<string, number>()
  extraWatchDirs.set(folderPath, dirs)
  dirs.set(dir, (dirs.get(dir) ?? 0) + 1)
  scheduleWatchSync(folderPath)

  let released = false
  return () => {
    if (released) return
    released = true
    const count = dirs.get(dir)
    if (count === undefined) return
    if (count > 1) dirs.set(dir, count - 1)
    else dirs.delete(dir)
    if (dirs.size === 0) extraWatchDirs.delete(folderPath)
    scheduleWatchSync(folderPath)
  }
}

/**
 * Watch the root, every expanded directory that has a listing, every directory
 * a compacted row swallowed, and every directory registered by an open editor
 * — exactly what is on screen, plus the hidden links whose contents decide how
 * those rows collapse. Watching recursively instead would spend thousands of
 * inotify watches on trees the user cannot see.
 */
function scheduleWatchSync(folderPath: string): void {
  clearTimeout(watchTimers.get(folderPath))

  watchTimers.set(
    folderPath,
    setTimeout(() => {
      watchTimers.delete(folderPath)
      const tree = folders.get(folderPath)
      const extra = extraWatchDirs.get(folderPath)
      if (!tree && !extra) {
        // Nothing left to watch, and the folder may already be released —
        // re-announcing an empty set would only respawn its watcher.
        watchedSignatures.delete(folderPath)
        return
      }
      const dirs = [
        ...new Set([
          ...(tree ? ['', ...tree.expanded].filter((dir) => tree.children.has(dir)) : []),
          ...(tree ? hopOwners(tree).keys() : []),
          ...(extra?.keys() ?? [])
        ])
      ]
      // A refresh reloads every listing without changing the set, so skip the
      // round trip when the watcher would be told exactly what it holds.
      const signature = dirs.join('\u0000')
      if (watchedSignatures.get(folderPath) === signature) return
      watchedSignatures.set(folderPath, signature)
      backend.files.watchDirs(folderPath, dirs).catch((e) => console.warn('Explorer watch sync failed:', e))
    }, WATCH_SYNC_DELAY_MS)
  )
}

let listenersBooted = false

/** Boots the process-wide freshness listeners; safe to call repeatedly. */
export function ensureFileTreeListeners(): void {
  if (listenersBooted) return
  listenersBooted = true

  void backend.files.onChanged((event) => {
    void invalidateDirs(event.folder_path, event.dirs)
  })

  // Exclude globs, gitignore handling and compaction all live in settings, and
  // any of them can change what a listing contains.
  void backend.settings.onChanged(() => {
    for (const folderPath of [...folders.keys()]) {
      void refreshFolderTree(folderPath)
      markProjectFilesStale(folderPath)
    }
  })

  // Safety net for the file events Linux watchers miss, mirroring VS Code's
  // refresh on window focus.
  void platform.focus.onChanged((focused) => {
    if (!focused) return
    for (const folderPath of [...folders.keys()]) void refreshFolderTree(folderPath, true)
  })
}
