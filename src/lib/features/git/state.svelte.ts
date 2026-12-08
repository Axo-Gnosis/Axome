// Folder-keyed git state module using Svelte 5 runes.
//
// One entry per open folder holds everything the git sidebar and rail read:
// the working-tree summary, the commit graph, and the stash count/list.
// Freshness comes from backend events, in-app mutation refreshes, window-focus
// refreshes, and a cheap active-folder reconciliation poll. All summary reads
// funnel through the same coalescing queue so slow `git status` calls never
// overlap or build a backlog.
//
// Two guards keep concurrent reads from fighting a mutation:
//   - `epoch`: bumped by `runGitAction` when a mutation lands; a summary read
//     that started before the bump is discarded on arrival.
//   - `lastApplied`: a summary read never overwrites one that started later.
// Without them a slow pre-mutation `git status` lands after the post-mutation
// one and the working tree visibly bounces.

import { backend } from '$lib/api/backend'
import { withTrashFallback } from '$lib/features/files/trash'
import { syncCommitTemplate } from '$lib/features/git/commit.svelte'
import { withConflictMarkerConfirm } from '$lib/features/git/errors'
import { discardChanges, stageChanges, unstageChanges } from '$lib/features/git/summaryPatches'
import { createFolderKeyedStore } from '$lib/state/folderKeyedStore.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import type { GitSummary, GitTag, GraphCommit, StashEntry } from '$lib/types/backend'
import { platform } from '$lib/platform'

const GRAPH_PAGE_SIZE = 100
const RECONCILE_INTERVAL_MS = 2_000

export interface GitFreshness {
  readError: string | null
  watchError: string | null
}

interface RepoState extends GitFreshness {
  summary: GitSummary | null
  /** null = never loaded; loaded once the graph is on screen. */
  graph: GraphCommit[] | null
  graphLimit: number
  graphHasMore: boolean
  tags: GitTag[] | null
  stashCount: number | null
  /** null = never loaded; the list is costlier than the count, so only the stash tab loads it. */
  stashes: StashEntry[] | null
  /** Bumped when the watcher reports a change or a mutation settles; never by the reconcile poll. */
  revision: number
}

export type RefreshScope = 'summary' | 'all'

const gitStore = createFolderKeyedStore<RepoState>()

interface RefreshQueue {
  pendingScope: RefreshScope | null
  promise: Promise<void>
}

interface FolderRuntime {
  epoch: number
  lastApplied: number
  inFlightActions: number
  pendingActionScope: RefreshScope | null
  loads: Map<'graph' | 'stashes' | 'tags' | 'watch', Promise<void>>
  refreshQueue: RefreshQueue | null
  reconciliation: Promise<void> | null
  activeRefs: number
  activeReady: Promise<void> | null
}

const runtimes = new Map<string, FolderRuntime>()
let nextSeq = 0

function ensureEntry(folderPath: string) {
  if (!gitStore.has(folderPath)) {
    gitStore.set(folderPath, {
      summary: null,
      graph: null,
      graphLimit: GRAPH_PAGE_SIZE,
      graphHasMore: false,
      tags: null,
      stashCount: null,
      stashes: null,
      revision: 0,
      readError: null,
      watchError: null
    })
    runtimes.set(folderPath, {
      epoch: 0,
      lastApplied: 0,
      inFlightActions: 0,
      pendingActionScope: null,
      loads: new Map(),
      refreshQueue: null,
      reconciliation: null,
      activeRefs: 0,
      activeReady: null
    })
  }
}

function summariesEqual(a: GitSummary | null | undefined, b: GitSummary): boolean {
  if (!a) return false
  if (
    a.is_repo !== b.is_repo ||
    a.branch !== b.branch ||
    a.base_ref !== b.base_ref ||
    a.ahead !== b.ahead ||
    a.behind !== b.behind ||
    a.staged_count !== b.staged_count ||
    a.unstaged_count !== b.unstaged_count ||
    a.untracked_count !== b.untracked_count ||
    a.upstream !== b.upstream ||
    a.detached !== b.detached ||
    a.unborn !== b.unborn ||
    a.head !== b.head ||
    a.message_template !== b.message_template ||
    a.conflicts.length !== b.conflicts.length ||
    JSON.stringify(a.operation) !== JSON.stringify(b.operation) ||
    a.changes.length !== b.changes.length
  ) {
    return false
  }

  for (let i = 0; i < a.changes.length; i++) {
    const left = a.changes[i]
    const right = b.changes[i]
    if (
      left.path !== right.path ||
      left.status !== right.status ||
      left.staged !== right.staged ||
      left.additions !== right.additions ||
      left.deletions !== right.deletions
    ) {
      return false
    }
  }

  for (let i = 0; i < a.conflicts.length; i++) {
    if (a.conflicts[i].path !== b.conflicts[i].path || a.conflicts[i].kind !== b.conflicts[i].kind) {
      return false
    }
  }

  return true
}

/** Same commits with the same ref decorations; a refresh that changes neither keeps the rendered rows. */
function graphsEqual(a: GraphCommit[] | null, b: GraphCommit[]): boolean {
  if (!a || a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    if (a[i].hash !== b[i].hash || a[i].refs.length !== b[i].refs.length) return false
    for (let ref = 0; ref < a[i].refs.length; ref++) {
      const left = a[i].refs[ref]
      const right = b[i].refs[ref]
      if (left.kind !== right.kind || left.name !== right.name || left.current !== right.current) return false
    }
  }
  return true
}

// READ //
export function getGitSummary(folderPath: string): GitSummary | null {
  return gitStore.get(folderPath)?.summary ?? null
}

/** Changes whenever content read from the repository may be stale, even when the summary is identical. */
export function getGitRevision(folderPath: string): number {
  return gitStore.get(folderPath)?.revision ?? 0
}

function bumpRevision(folderPath: string) {
  const entry = gitStore.get(folderPath)
  if (entry) gitStore.patch(folderPath, { revision: entry.revision + 1 })
}

/** A path can appear in both staged and unstaged changes. */
export function gitChangedCount(summary: GitSummary | null): number {
  return summary ? new Set(summary.changes.map(({ path }) => path)).size : 0
}

/** Total tracked line additions and deletions across staged and unstaged changes. */
export function gitLineTotals(summary: GitSummary | null): { additions: number; deletions: number } {
  if (!summary) return { additions: 0, deletions: 0 }
  let additions = 0
  let deletions = 0
  for (const change of summary.changes) {
    additions += change.additions ?? 0
    deletions += change.deletions ?? 0
  }
  return { additions, deletions }
}

const healthyFreshness: GitFreshness = { readError: null, watchError: null }

export function getGitFreshness(folderPath: string): GitFreshness {
  return gitStore.get(folderPath) ?? healthyFreshness
}

export function getGitGraph(folderPath: string): GraphCommit[] | null {
  return gitStore.get(folderPath)?.graph ?? null
}

export function getGraphHasMore(folderPath: string): boolean {
  return gitStore.get(folderPath)?.graphHasMore ?? false
}

export function getTags(folderPath: string): GitTag[] | null {
  return gitStore.get(folderPath)?.tags ?? null
}

export function getStashCount(folderPath: string): number {
  return gitStore.get(folderPath)?.stashCount ?? 0
}

export function getStashes(folderPath: string): StashEntry[] | null {
  return gitStore.get(folderPath)?.stashes ?? null
}

// REFRESH //
async function refreshGitNow(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  const epoch = rt.epoch
  const seq = ++nextSeq
  try {
    const summary = await backend.git.getSummary(folderPath)
    // A mutation landed meanwhile; its own refresh follows.
    if (runtimes.get(folderPath) !== rt || rt.epoch !== epoch) return
    // A read that started later already settled.
    if (rt.lastApplied > seq) return
    rt.lastApplied = seq
    const patch: Partial<RepoState> = { readError: null }
    if (!summariesEqual(getGitSummary(folderPath), summary)) patch.summary = summary
    syncCommitTemplate(folderPath, summary)
    // Non-repositories have nothing to watch; never report that expected state
    // as degraded freshness.
    if (!summary.is_repo) patch.watchError = null
    gitStore.patch(folderPath, patch)
  } catch (error) {
    if (runtimes.get(folderPath) !== rt || rt.epoch !== epoch || rt.lastApplied > seq) {
      return
    }
    rt.lastApplied = seq
    gitStore.patch(folderPath, { readError: getErrorMessage(error) })
    console.error(`Failed to refresh git for ${folderPath}:`, error)
  }
}

async function refreshGraph(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  try {
    const graphLimit = gitStore.get(folderPath)!.graphLimit
    const result = await backend.git.getGraph(folderPath, graphLimit + 1)
    if (runtimes.get(folderPath) !== rt) return
    const graph = result.slice(0, graphLimit)
    const patch: Partial<RepoState> = { graphHasMore: result.length > graphLimit }
    if (!graphsEqual(getGitGraph(folderPath), graph)) patch.graph = graph
    gitStore.patch(folderPath, patch)
  } catch (e) {
    console.error(`Failed to load git graph for ${folderPath}:`, e)
  }
}

async function refreshStashCount(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  try {
    const stashCount = await backend.git.stashCount(folderPath)
    if (runtimes.get(folderPath) !== rt) return
    gitStore.patch(folderPath, { stashCount })
  } catch (e) {
    console.error(`Failed to count stashes for ${folderPath}:`, e)
  }
}

async function refreshStashes(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  try {
    const stashes = await backend.git.stashList(folderPath)
    if (runtimes.get(folderPath) !== rt) return
    gitStore.patch(folderPath, { stashes, stashCount: stashes.length })
  } catch (e) {
    console.error(`Failed to list stashes for ${folderPath}:`, e)
  }
}

async function refreshTags(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  try {
    const tags = await backend.git.listTags(folderPath)
    if (runtimes.get(folderPath) !== rt) return
    gitStore.patch(folderPath, { tags })
  } catch (e) {
    console.error(`Failed to list tags for ${folderPath}:`, e)
  }
}

/** Coalesce a first load per folder+kind; later callers join the in-flight promise. */
function loadOnce(
  rt: FolderRuntime,
  kind: 'graph' | 'stashes' | 'tags' | 'watch',
  load: () => Promise<void>
): Promise<void> {
  const existing = rt.loads.get(kind)
  if (existing) return existing
  const promise = load().finally(() => {
    if (rt.loads.get(kind) === promise) rt.loads.delete(kind)
  })
  rt.loads.set(kind, promise)
  return promise
}

/** Load the graph if it was never loaded; refreshes keep it current afterwards. */
export function loadGraph(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt || getGitGraph(folderPath)) return Promise.resolve()
  return loadOnce(rt, 'graph', () =>
    Promise.all([refreshGraph(folderPath), refreshStashCount(folderPath)]).then(() => undefined)
  )
}

export async function loadMoreGraph(folderPath: string): Promise<void> {
  const entry = gitStore.get(folderPath)
  if (!entry) return
  gitStore.patch(folderPath, { graphLimit: entry.graphLimit + GRAPH_PAGE_SIZE })
  await refreshGraph(folderPath)
}

/** Load tags on first use; full repository refreshes keep them current afterwards. */
export function loadTags(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt || getTags(folderPath)) return Promise.resolve()
  return loadOnce(rt, 'tags', () => refreshTags(folderPath))
}

/** Load the stash list if it was never loaded; refreshes keep it current afterwards. */
export function loadStashes(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt || getStashes(folderPath)) return Promise.resolve()
  return loadOnce(rt, 'stashes', () => refreshStashes(folderPath))
}

type RepoRefreshListener = (folderPath: string) => Promise<void> | void
const repoListeners = new Set<RepoRefreshListener>()

/** Join every full refresh (branches state subscribes here; it cannot import this module's refresh without a cycle). */
export function onRepoRefresh(listener: RepoRefreshListener): void {
  repoListeners.add(listener)
}

/**
 * Refresh what the folder has loaded. `'summary'` after index-only changes;
 * `'all'` when refs may have moved (graph, stash, branches too).
 */
async function refreshRepoNow(folderPath: string, scope: RefreshScope): Promise<void> {
  if (!gitStore.has(folderPath)) return
  if (scope === 'summary') return refreshGitNow(folderPath)
  const entry = gitStore.get(folderPath)
  await Promise.all([
    refreshGitNow(folderPath),
    entry?.graph ? refreshGraph(folderPath) : undefined,
    entry?.stashes ? refreshStashes(folderPath) : refreshStashCount(folderPath),
    entry?.tags ? refreshTags(folderPath) : undefined,
    ...[...repoListeners].map((listener) => listener(folderPath))
  ])
}

function refreshRepo(folderPath: string, scope: RefreshScope): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return Promise.resolve()
  const existing = rt.refreshQueue
  if (existing) {
    existing.pendingScope = scope === 'all' || existing.pendingScope === 'all' ? 'all' : 'summary'
    return existing.promise
  }

  const queue: RefreshQueue = { pendingScope: null, promise: Promise.resolve() }
  queue.promise = (async () => {
    let currentScope = scope
    while (runtimes.get(folderPath) === rt) {
      await refreshRepoNow(folderPath, currentScope)
      const nextScope = queue.pendingScope
      if (!nextScope) return
      queue.pendingScope = null
      currentScope = nextScope
    }
  })().finally(() => {
    if (rt.refreshQueue === queue) rt.refreshQueue = null
  })
  rt.refreshQueue = queue
  return queue.promise
}

/** Refresh only working-tree state through the serialized repo queue. */
export function refreshGit(folderPath: string): Promise<void> {
  return refreshRepo(folderPath, 'summary')
}

/** Refresh matching cache entries, including their hooks, without creating any new entries. */
export async function refreshLoadedRepositories(affects: (folderPath: string) => boolean): Promise<Set<string>> {
  const refreshed = new Set([...gitStore.keys()].filter(affects))
  await Promise.all([...refreshed].map((folderPath) => refreshRepo(folderPath, 'all')))
  return refreshed
}

// MUTATE //

/**
 * Run a git mutation against a folder, then refresh. An `optimistic` patch is
 * applied to the summary before the backend call so the UI moves instantly.
 * Success resolves after the refresh; failures reject at once so follow-up
 * prompts don't wait on it, while the refresh restores ground truth behind them.
 */
export async function runGitAction<T>(
  folderPath: string,
  fn: (path: string) => Promise<T>,
  options: { scope?: RefreshScope; optimistic?: (summary: GitSummary) => GitSummary } = {}
): Promise<T> {
  const rt = runtimes.get(folderPath)
  const scope = options.scope ?? 'all'
  const current = rt ? getGitSummary(folderPath) : null
  if (options.optimistic && current) gitStore.patch(folderPath, { summary: options.optimistic(current) })
  if (rt) rt.inFlightActions++
  const settle = (): Promise<void> => {
    if (!rt || runtimes.get(folderPath) !== rt) return Promise.resolve()
    const remaining = --rt.inFlightActions
    rt.epoch++
    const pendingScope = remaining > 0 ? null : rt.pendingActionScope
    if (pendingScope) rt.pendingActionScope = null
    return refreshRepo(folderPath, scope === 'all' || pendingScope === 'all' ? 'all' : 'summary').finally(() =>
      bumpRevision(folderPath)
    )
  }
  let result: T
  try {
    result = await fn(folderPath)
  } catch (error) {
    void settle()
    throw error
  }
  await settle()
  return result
}

export function stageFiles(folderPath: string, files: string[]): Promise<boolean> {
  return withConflictMarkerConfirm((allow) =>
    runGitAction(folderPath, (path) => backend.git.paths(path, { kind: 'stage', files, allowConflictMarkers: allow }), {
      scope: 'summary',
      optimistic: (summary) => stageChanges(summary, files)
    })
  )
}

export function stageAll(folderPath: string): Promise<boolean> {
  return withConflictMarkerConfirm((allow) =>
    runGitAction(
      folderPath,
      (path) => backend.git.paths(path, { kind: 'stage', files: null, allowConflictMarkers: allow }),
      {
        scope: 'summary',
        optimistic: (summary) => stageChanges(summary, null)
      }
    )
  )
}

export function unstageFiles(folderPath: string, files: string[]): Promise<void> {
  return runGitAction(folderPath, (path) => backend.git.paths(path, { kind: 'unstage', files }), {
    scope: 'summary',
    optimistic: (summary) => unstageChanges(summary, files)
  })
}

export function unstageAll(folderPath: string): Promise<void> {
  return runGitAction(folderPath, (path) => backend.git.paths(path, { kind: 'unstage', files: null }), {
    scope: 'summary',
    optimistic: (summary) => unstageChanges(summary, null)
  })
}

export function discardFiles(folderPath: string, files: string[]): Promise<boolean> {
  return withTrashFallback((permanent) =>
    runGitAction(folderPath, (path) => backend.git.paths(path, { kind: 'discard', files, permanent }), {
      scope: 'summary',
      optimistic: (summary) => discardChanges(summary, files)
    })
  )
}

export function discardAll(folderPath: string): Promise<boolean> {
  return withTrashFallback((permanent) =>
    runGitAction(folderPath, (path) => backend.git.paths(path, { kind: 'discard', files: null, permanent }), {
      scope: 'summary',
      optimistic: (summary) => discardChanges(summary, null)
    })
  )
}

// LIFECYCLE //

let changedListenerReady: Promise<void> | null = null
let focusListenerReady: Promise<void> | null = null

function ensureGitChangedListener(): Promise<void> {
  if (changedListenerReady) return changedListenerReady
  changedListenerReady = backend.git
    .onChanged(({ folder_path, scope, error }) => {
      const rt = runtimes.get(folder_path)
      if (!rt) return
      bumpRevision(folder_path)
      if (error !== null) {
        if (getGitSummary(folder_path)?.is_repo !== false) {
          gitStore.patch(folder_path, { watchError: error })
        }
        // Only a reported degradation rearms the watcher. Ordinary changes
        // stay on the cheap refresh path.
        void armGitWatch(folder_path)
      }
      if (rt.inFlightActions > 0) {
        rt.pendingActionScope = scope === 'all' || rt.pendingActionScope === 'all' ? 'all' : 'summary'
        return
      }
      void refreshRepo(folder_path, scope)
    })
    .then(() => undefined)
    .catch((error) => {
      changedListenerReady = null
      throw error
    })
  return changedListenerReady
}

function ensureFocusListener(): Promise<void> {
  if (focusListenerReady) return focusListenerReady
  focusListenerReady = platform.focus
    .onChanged((focused) => {
      if (!focused) return
      for (const [folderPath, rt] of runtimes) {
        if (rt.activeRefs > 0) void reconcileActiveFolder(folderPath, true)
      }
    })
    .then(() => undefined)
    .catch((error) => {
      focusListenerReady = null
      throw error
    })
  return focusListenerReady
}

/** Boots the process-wide freshness listeners; safe to call repeatedly. */
function ensureGitListeners(): Promise<void> {
  return Promise.all([ensureGitChangedListener(), ensureFocusListener()]).then(() => undefined)
}

function armGitWatch(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return Promise.resolve()

  return loadOnce(rt, 'watch', async () => {
    try {
      // Listener registration must win the startup race with both watch
      // activation and the first status read.
      await ensureGitListeners()
      if (runtimes.get(folderPath) !== rt) return
      await backend.git.watch(folderPath)
      if (runtimes.get(folderPath) === rt) gitStore.patch(folderPath, { watchError: null })
    } catch (error) {
      if (runtimes.get(folderPath) === rt && getGitSummary(folderPath)?.is_repo !== false) {
        gitStore.patch(folderPath, { watchError: getErrorMessage(error) })
      }
      console.warn(`Git watch failed for ${folderPath}:`, error)
    }
  })
}

/**
 * Poll ticks refresh the summary only; a forced pass (window focus) refreshes
 * everything loaded, since refs may have moved while events were missed.
 */
async function reconcileActiveFolder(folderPath: string, forceFinalPass = false): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  await rt.activeReady
  if (runtimes.get(folderPath) !== rt || rt.activeRefs === 0) return

  const scope: RefreshScope = forceFinalPass ? 'all' : 'summary'
  const existing = rt.reconciliation
  if (existing) {
    if (forceFinalPass) await refreshRepo(folderPath, scope)
    return
  }
  if (!forceFinalPass && rt.refreshQueue) return

  const reconciliation = (async () => {
    const wasRepo = gitStore.get(folderPath)?.summary?.is_repo
    await refreshRepo(folderPath, scope)
    if (runtimes.get(folderPath) !== rt) return
    const state = gitStore.get(folderPath)
    if (
      state?.summary?.is_repo !== false &&
      (state?.watchError || (wasRepo === false && state?.summary?.is_repo === true))
    ) {
      await armGitWatch(folderPath)
    }
  })().finally(() => {
    if (rt.reconciliation === reconciliation) rt.reconciliation = null
  })
  rt.reconciliation = reconciliation
  await reconciliation
}

/** Start or repair the folder watcher, then refresh requested state. */
export async function ensureGitWatch(folderPath: string, scope: RefreshScope = 'summary'): Promise<void> {
  // A completed init/clone must not resurrect state after its last tab closed.
  const rt = runtimes.get(folderPath)
  if (!rt) return
  await armGitWatch(folderPath)
  if (runtimes.get(folderPath) !== rt) return
  await refreshRepo(folderPath, scope)
}

/** Reconcile only while this folder is selected in the workbench. */
export function activateGitFolder(folderPath: string): () => void {
  ensureEntry(folderPath)
  const rt = runtimes.get(folderPath)!
  const refs = rt.activeRefs++
  gitStore.startPolling(folderPath, {
    intervalMs: RECONCILE_INTERVAL_MS,
    tick: (path) => reconcileActiveFolder(path)
  })
  if (refs === 0) {
    const ready: Promise<void> = Promise.resolve().then(() =>
      runtimes.get(folderPath) === rt && rt.activeReady === ready ? ensureGitWatch(folderPath) : undefined
    )
    rt.activeReady = ready
  }

  return () => {
    if (runtimes.get(folderPath) !== rt) return
    gitStore.stopPolling(folderPath)
    if (--rt.activeRefs === 0) rt.activeReady = null
  }
}

/** Forget the folder's git state; called when the workbench releases the folder. */
export function releaseGitFolder(folderPath: string): void {
  gitStore.delete(folderPath)
  runtimes.delete(folderPath)
}
