// Only plain read results survive a focus switch. Reads serialize per resource,
// not per repo: a slow graph must never delay status, and a watcher storm
// must never keep a completed action busy.

import { backend } from '$lib/api/backend'
import { withTrashFallback } from '$lib/features/files/trash'
import { syncCommitTemplate } from '$lib/features/git/commit.svelte'
import { withConflictMarkerConfirm } from '$lib/features/git/errors'
import { discardChanges, stageChanges, unstageChanges } from '$lib/features/git/summaryPatches'
import { createReadQueue } from '$lib/state/readQueue'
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
  graph: GraphCommit[] | null
  graphLimit: number
  graphHasMore: boolean
  tags: GitTag[] | null
  stashes: StashEntry[] | null
  /** A stash index or tag name from a prior claim isn't safe to act on. */
  previewStashes: StashEntry[] | null
  previewTags: GitTag[] | null
  /** Bumped once the status read after a watcher change or a settled mutation lands; never by the reconcile poll. */
  revision: number
}

export type RefreshScope = 'summary' | 'all'

const gitStore = createFolderKeyedStore<RepoState>()

type ReadKind = 'summary' | 'graph' | 'stashes' | 'tags' | 'watch' | RepoListener

interface FolderRuntime {
  epoch: number
  inFlightActions: number
  pendingActionScope: RefreshScope | null
  reads: Map<ReadKind, ReturnType<typeof createReadQueue>>
  confirmed: GitSummary | null
  reconciliation: Promise<void> | null
  activeRefs: number
  activeReady: Promise<void> | null
}

const runtimes = new Map<string, FolderRuntime>()

/** Keep only the first graph page and never cache a speculative stage/discard. */
export function snapshotGit(folderPath: string) {
  const entry = gitStore.get(folderPath)
  const summary = runtimes.get(folderPath)?.confirmed ?? entry?.summary
  // Don't show Init or Clone until Git confirms there's still no repository.
  if (!entry || !summary?.is_repo) return
  return {
    summary,
    graph: entry.graph?.slice(0, GRAPH_PAGE_SIZE) ?? null,
    graphHasMore: entry.graphHasMore || (entry.graph?.length ?? 0) > GRAPH_PAGE_SIZE,
    stashes: entry.stashes ?? entry.previewStashes,
    tags: entry.tags ?? entry.previewTags
  }
}

function ensureEntry(folderPath: string, snapshot?: ReturnType<typeof snapshotGit>) {
  if (!gitStore.has(folderPath)) {
    gitStore.set(folderPath, {
      summary: snapshot?.summary ?? null,
      graph: snapshot?.graph ?? null,
      graphLimit: GRAPH_PAGE_SIZE,
      graphHasMore: snapshot?.graphHasMore ?? false,
      tags: null,
      stashes: null,
      previewStashes: snapshot?.stashes ?? null,
      previewTags: snapshot?.tags ?? null,
      revision: 0,
      readError: null,
      watchError: null
    })
    runtimes.set(folderPath, {
      epoch: 0,
      inFlightActions: 0,
      pendingActionScope: null,
      reads: new Map(),
      confirmed: null,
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
      left.old_path !== right.old_path ||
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

/** Shallow boundaries, mailmaps and ref decorations may change without moving HEAD. */
function graphsEqual(a: GraphCommit[] | null, b: GraphCommit[]): boolean {
  if (!a || a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    const previous = a[i]
    const next = b[i]
    if (
      previous.hash !== next.hash ||
      previous.short_hash !== next.short_hash ||
      previous.author !== next.author ||
      previous.message !== next.message ||
      previous.date !== next.date ||
      previous.refs.length !== next.refs.length ||
      previous.parents.length !== next.parents.length ||
      previous.parents.some((hash, j) => hash !== next.parents[j])
    )
      return false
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
  const entry = gitStore.get(folderPath)
  return entry?.tags ?? entry?.previewTags ?? null
}

export function isTagPreview(folderPath: string): boolean {
  return !!gitStore.get(folderPath)?.previewTags
}

export function getStashCount(folderPath: string): number {
  return getStashes(folderPath)?.length ?? 0
}

export function getStashes(folderPath: string): StashEntry[] | null {
  const entry = gitStore.get(folderPath)
  return entry?.stashes ?? entry?.previewStashes ?? null
}

export function isStashPreview(folderPath: string): boolean {
  return !!gitStore.get(folderPath)?.previewStashes
}

// REFRESH //
async function refreshGitNow(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  const epoch = rt.epoch
  try {
    const summary = await backend.git.getSummary(folderPath)
    // A mutation landed meanwhile; its own refresh follows.
    if (runtimes.get(folderPath) !== rt || rt.epoch !== epoch) return
    const current = getGitSummary(folderPath)
    rt.confirmed = current && summariesEqual(current, summary) ? current : summary
    const patch: Partial<RepoState> = { readError: null, summary: rt.confirmed }
    syncCommitTemplate(folderPath, summary)
    // Non-repositories have nothing to watch; never report that expected state
    // as degraded freshness.
    if (!summary.is_repo) patch.watchError = null
    gitStore.patch(folderPath, patch)
  } catch (error) {
    if (runtimes.get(folderPath) !== rt || rt.epoch !== epoch) return
    // A failed first read cannot validate the previous claim's preview.
    gitStore.patch(folderPath, { readError: getErrorMessage(error), summary: rt.confirmed })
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

async function refreshStashes(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  try {
    const stashes = await backend.git.stashList(folderPath)
    if (runtimes.get(folderPath) !== rt) return
    // Dates and messages aren't identities. Two different stashes can have
    // identical metadata; a fresh list must still invalidate expanded files.
    gitStore.patch(folderPath, { stashes, previewStashes: null })
  } catch (e) {
    if (runtimes.get(folderPath) === rt) gitStore.patch(folderPath, { previewStashes: null })
    console.error(`Failed to list stashes for ${folderPath}:`, e)
  }
}

async function refreshTags(folderPath: string): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return
  try {
    const tags = await backend.git.listTags(folderPath)
    if (runtimes.get(folderPath) !== rt) return
    gitStore.patch(folderPath, { tags, previewTags: null })
  } catch (e) {
    if (runtimes.get(folderPath) === rt) gitStore.patch(folderPath, { previewTags: null })
    console.error(`Failed to list tags for ${folderPath}:`, e)
  }
}

function queue(folderPath: string, rt: FolderRuntime, kind: ReadKind, read: () => Promise<void>) {
  let lane = rt.reads.get(kind)
  if (!lane) {
    lane = createReadQueue(async () => {
      // A trailing read must not resurrect a released folder or cross a rapid reopen.
      if (runtimes.get(folderPath) === rt) await read()
    })
    rt.reads.set(kind, lane)
  }
  return lane
}

const readers = { summary: refreshGitNow, graph: refreshGraph, tags: refreshTags, stashes: refreshStashes }

function readRepo(folderPath: string, kind: keyof typeof readers, force = false): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return Promise.resolve()
  if (!force && gitStore.get(folderPath)?.[kind]) return Promise.resolve()
  const lane = queue(folderPath, rt, kind, () => readers[kind](folderPath))
  return force ? lane.refresh() : lane.load()
}

export function loadGraph(folderPath: string): Promise<void> {
  return readRepo(folderPath, 'graph')
}

export function loadMoreGraph(folderPath: string): Promise<void> {
  const entry = gitStore.get(folderPath)
  if (!entry) return Promise.resolve()
  gitStore.patch(folderPath, { graphLimit: entry.graphLimit + GRAPH_PAGE_SIZE })
  return readRepo(folderPath, 'graph', true)
}

export function loadTags(folderPath: string): Promise<void> {
  return readRepo(folderPath, 'tags')
}

export function loadStashes(folderPath: string): Promise<void> {
  return readRepo(folderPath, 'stashes')
}

type RepoListener = (folderPath: string) => Promise<void> | void
const repoListeners = new Set<RepoListener>()
const warmListeners = new Set<RepoListener>()

/** Re-read a list kept outside this module whenever its repository is fully invalidated. */
export function onRepoRefresh(listener: RepoListener): void {
  repoListeners.add(listener)
}

/** Load a list kept outside this module once per activation, joining any read already started. */
export function onRepoWarm(listener: RepoListener): void {
  warmListeners.add(listener)
}

/** The one place that decides what an activated repository loads. `force`
 * replaces a restored preview graph, which an ordinary load would keep. */
function warmRepo(folderPath: string, force: boolean): void {
  void readRepo(folderPath, 'graph', force)
  void loadStashes(folderPath)
  void loadTags(folderPath)
  for (const listener of warmListeners) void listener(folderPath)
}

/** Full invalidations include first loads that have not yet published a value.
 * Resolves once the registered lists have settled; graph, stashes and tags keep loading. */
function refreshRefs(folderPath: string, rt: FolderRuntime): Promise<void> {
  for (const kind of ['graph', 'stashes', 'tags'] as const) {
    if (rt.reads.has(kind)) void readRepo(folderPath, kind, true)
  }
  const lists = [...repoListeners].map((listener) =>
    queue(folderPath, rt, listener, async () => listener(folderPath)).refresh()
  )
  return Promise.all(lists).then(() => undefined)
}

function refreshRepo(folderPath: string, scope: RefreshScope): Promise<void> {
  const rt = runtimes.get(folderPath)
  if (!rt) return Promise.resolve()
  const summary = refreshGit(folderPath)
  if (scope === 'all') void refreshRefs(folderPath, rt)
  return summary
}

export function refreshGit(folderPath: string): Promise<void> {
  return readRepo(folderPath, 'summary', true)
}

/** Fully refresh every loaded repository `affects` selects. Each promise settles
 * once that repository's registered lists (branches, worktrees) are current. */
export function refreshLoadedRepositories(affects: (folderPath: string) => boolean): Map<string, Promise<void>> {
  const refreshed = new Map<string, Promise<void>>()
  for (const [folderPath, rt] of runtimes) {
    if (!affects(folderPath)) continue
    void refreshGit(folderPath)
    refreshed.set(folderPath, refreshRefs(folderPath, rt))
  }
  return refreshed
}

/** Refresh, then bump the revision: readers pair repository content with the
 * file list, so the bump waits until that list is current. */
function refreshAndBump(folderPath: string, rt: FolderRuntime, scope: RefreshScope): Promise<void> {
  const epoch = rt.epoch
  return refreshRepo(folderPath, scope).finally(() => {
    if (runtimes.get(folderPath) === rt && rt.epoch === epoch) bumpRevision(folderPath)
  })
}

// MUTATE //

/** Git's reply is authoritative for completion. Only callers that consume fresh
 * state (e.g. a paused sequencer) need to wait for a subsequent status scan. */
export async function runGitAction<T>(
  folderPath: string,
  fn: (path: string) => Promise<T>,
  options: { scope?: RefreshScope; optimistic?: (summary: GitSummary) => GitSummary; waitForSummary?: boolean } = {}
): Promise<T> {
  const rt = runtimes.get(folderPath)
  const scope = options.scope ?? 'all'
  const current = rt ? getGitSummary(folderPath) : null
  if (rt && current && !rt.confirmed) {
    // A preview may be minutes old. Never mutate a different HEAD/index on
    // the strength of a click made while its first read was in flight.
    await rt.reads.get('summary')?.load()
    if (runtimes.get(folderPath) !== rt || rt.confirmed !== current) {
      throw new Error('Git status changed. Review the current changes and try again.')
    }
  }
  if (rt) {
    rt.inFlightActions++
    rt.epoch++
  }
  if (options.optimistic && current) gitStore.patch(folderPath, { summary: options.optimistic(current) })
  const settle = (): Promise<void> => {
    if (!rt || runtimes.get(folderPath) !== rt) return Promise.resolve()
    const remaining = --rt.inFlightActions
    rt.epoch++
    const pendingScope = remaining > 0 ? null : rt.pendingActionScope
    if (pendingScope) rt.pendingActionScope = null
    return refreshAndBump(folderPath, rt, scope === 'all' || pendingScope === 'all' ? 'all' : 'summary')
  }
  let result: T
  try {
    result = await fn(folderPath)
  } catch (error) {
    void settle()
    throw error
  }
  const refresh = settle()
  if (options.waitForSummary) await refresh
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
      if (error !== null) {
        if (getGitSummary(folder_path)?.is_repo !== false) {
          gitStore.patch(folder_path, { watchError: error })
          // Only a reported degradation on a repository rearms the watcher.
          // Ordinary changes stay on the cheap refresh path.
          void armGitWatch(folder_path)
        }
      }
      // The settling action refreshes and bumps for this change too.
      if (rt.inFlightActions > 0) {
        rt.pendingActionScope = scope === 'all' || rt.pendingActionScope === 'all' ? 'all' : 'summary'
        return
      }
      void refreshAndBump(folder_path, rt, scope)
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

  return queue(folderPath, rt, 'watch', async () => {
    try {
      // Listen before arming. Activation also reconciles after setup.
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
  }).load()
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
  if (!forceFinalPass && (rt.inFlightActions || rt.reads.get('summary')?.busy)) return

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
      // Status polls never re-read refs; anything that moved while the watcher
      // was down (or before the repository existed) needs one full pass.
      if (runtimes.get(folderPath) === rt && !gitStore.get(folderPath)?.watchError) {
        await refreshRepo(folderPath, 'all')
      }
    }
  })().finally(() => {
    if (rt.reconciliation === reconciliation) rt.reconciliation = null
  })
  rt.reconciliation = reconciliation
  await reconciliation
}

/** Start or repair the folder watcher, then refresh requested state. */
export async function ensureGitWatch(
  folderPath: string,
  scope: RefreshScope = 'summary',
  current: () => boolean = () => true
): Promise<void> {
  // A completed init/clone must not resurrect state after its last tab closed.
  const rt = runtimes.get(folderPath)
  if (!rt) return
  if (getGitSummary(folderPath)?.is_repo === false) {
    await refreshRepo(folderPath, scope)
    if (!current() || runtimes.get(folderPath) !== rt || !rt.confirmed?.is_repo) return
  }
  await armGitWatch(folderPath)
  if (!current() || runtimes.get(folderPath) !== rt) return
  await refreshRepo(folderPath, scope)
}

/** Reconcile only while this folder is selected in the workbench. */
export function activateGitFolder(folderPath: string, snapshot?: ReturnType<typeof snapshotGit>): () => void {
  ensureEntry(folderPath, snapshot)
  const rt = runtimes.get(folderPath)!
  const refs = rt.activeRefs++
  gitStore.startPolling(folderPath, {
    intervalMs: RECONCILE_INTERVAL_MS,
    tick: (path) => reconcileActiveFolder(path)
  })
  if (refs === 0) {
    // Wait until the first summary confirms this folder is a repository before
    // arming the watcher, so non-repo folders (e.g. Space) never churn git_watch.
    rt.activeReady = (async () => {
      const first = refreshGit(folderPath)
      if (snapshot?.summary?.is_repo) warmRepo(folderPath, true)
      await first
      if (runtimes.get(folderPath) !== rt) return
      const before = rt.confirmed
      if (!before?.is_repo) return
      if (!snapshot?.summary?.is_repo) warmRepo(folderPath, false)
      await armGitWatch(folderPath)
      if (runtimes.get(folderPath) !== rt) return
      await refreshGit(folderPath)
      if (runtimes.get(folderPath) !== rt || !rt.confirmed?.is_repo) return
      // Equal summaries (including HEAD) keep their identity. Ref-only edits missed during
      // registration are reconciled on window focus or the next full watcher event.
      if (rt.confirmed !== before) void refreshRefs(folderPath, rt)
    })()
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
