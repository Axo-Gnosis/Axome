// Folder-keyed branches state using Svelte 5 runes.
//
// Owns the Branches view list, preferences, recents,
// and fetch state. Preferences persist per folder in Host KV,
// shared by browser tabs and scoped by window label on desktop.

import { backend } from '$lib/api/backend'
import { createGitPrefs } from '$lib/features/git/prefs'
import { onRepoRefresh, onRepoWarm, runGitAction } from '$lib/features/git/state.svelte'
import { createFolderKeyedStore } from '$lib/state/folderKeyedStore.svelte'
import { platform } from '$lib/platform'
import type { BranchSummary } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { record } from '$lib/utils/record'

// TYPES //

export type BranchLayout = 'list' | 'tree'
export type BranchSort = 'date' | 'alpha'

export interface BranchesViewPrefs {
  layout: BranchLayout
  sort: BranchSort
  showRemote: boolean
  /** Most-recently checked-out local branches; capped at 10. */
  recent: string[]
}

const DEFAULT_PREFS: BranchesViewPrefs = {
  layout: 'tree',
  sort: 'date',
  showRemote: false,
  recent: []
}

const RECENT_CAP = 10

interface FolderEntry {
  list: BranchSummary[]
  prefs: BranchesViewPrefs
  fetching: boolean
  fetchedThisSession: boolean
  lastFetchedAt: number | null
  preview?: boolean
  /** A failed first read leaves no usable branch choices. */
  error?: string | null
}

// MODULE STATE //

const branchStore = createFolderKeyedStore<FolderEntry>()

// Concurrent loadFor() calls coalesce into the same in-flight
// promise. Cleared on success or failure; re-entrancy from a
// different folder starts a fresh fetch.
const inFlightLoads = new Map<string, Promise<void>>()
const inFlightFetches = new Map<string, Promise<void>>()

interface LoadOptions {
  autoFetch?: boolean
}

// READ ACCESSORS //

/** Read-only accessor; returns undefined for folders that haven't
 * been loaded yet. Callers should treat undefined as "loading" and
 * render a skeleton. */
export const byFolder = {
  get(folderPath: string): FolderEntry | undefined {
    return branchStore.get(folderPath)
  }
}

/** A list read this session has arrived; a missing entry, a restored preview or a failed read is not one, so offer no choices from it. */
export function hasBranchList(folderPath: string): boolean {
  const entry = branchStore.get(folderPath)
  return !!entry && !entry.preview && !entry.error
}

export function branchListError(folderPath: string): string | null {
  return branchStore.get(folderPath)?.error ?? null
}

/** Forget the folder's branch state; called when the workbench releases the folder. */
export function releaseBranchFolder(folderPath: string) {
  branchStore.delete(folderPath)
  preferences.release(folderPath)
  inFlightLoads.delete(folderPath)
  inFlightFetches.delete(folderPath)
}

// PERSISTENCE //

function prefsKey(folderPath: string): string {
  const scope = platform.native ? platform.clientId : 'web'
  return `branchesView:${scope}:${folderPath}`
}

const preferences = createGitPrefs(prefsKey, extractPrefs, (folderPath, prefs) =>
  branchStore.patch(folderPath, { prefs })
)
export const retryBranchPrefs = preferences.retry

async function loadPrefs(folderPath: string): Promise<void> {
  try {
    await preferences.load(folderPath)
  } catch (error) {
    console.warn(`Failed to load branch preferences for ${folderPath}:`, error)
  }
}

function extractPrefs(blob: unknown): BranchesViewPrefs {
  const v = record(blob)
  const layout: BranchLayout = v.layout === 'list' ? 'list' : 'tree'
  const sort: BranchSort = v.sort === 'alpha' ? 'alpha' : 'date'
  const showRemote = typeof v.showRemote === 'boolean' ? v.showRemote : false
  const recentRaw = Array.isArray(v.recent) ? v.recent : []
  const recent = recentRaw.filter((s): s is string => typeof s === 'string' && s.length > 0).slice(0, RECENT_CAP)
  return { layout, sort, showRemote, recent }
}

// ENTRY BOOKKEEPING //

function patchPrefs(folderPath: string, patch: Partial<BranchesViewPrefs>) {
  const current = branchStore.get(folderPath)
  if (!current) return
  const nextPrefs = { ...current.prefs, ...patch }
  branchStore.set(folderPath, { ...current, prefs: nextPrefs })
  preferences.edit(folderPath, patch, nextPrefs)
}

// LIFECYCLE //

/** Show the last list as a preview; activation's warm pass reads the fresh one. */
export function restoreBranches(folderPath: string, { list, prefs }: FolderEntry) {
  branchStore.set(folderPath, {
    list,
    prefs,
    preview: true,
    fetching: false,
    fetchedThisSession: false,
    lastFetchedAt: null
  })
}

/** Load the branch list once, and retry any preference read that failed. */
export function loadFor(folderPath: string, options: LoadOptions = {}): Promise<void> {
  const autoFetch = options.autoFetch ?? true
  const generation = branchStore.generation(folderPath)
  const existing = inFlightLoads.get(folderPath)
  if (existing) {
    if (!autoFetch) return existing
    return existing.then(() => {
      if (branchStore.generation(folderPath) === generation) return autoFetchOnce(folderPath)
    })
  }
  if (hasBranchList(folderPath)) {
    if (autoFetch) void autoFetchOnce(folderPath)
    return loadPrefs(folderPath)
  }

  let promise: Promise<void>
  promise = (async () => {
    let list: BranchSummary[] = []
    let error: string | null = null
    try {
      list = await backend.git.listBranches(folderPath)
    } catch (e) {
      console.error(`Failed to load branches for ${folderPath}:`, e)
      error = getErrorMessage(e)
    }
    if (branchStore.generation(folderPath) !== generation) return
    branchStore.set(folderPath, {
      list,
      error,
      prefs: branchStore.get(folderPath)?.prefs ?? { ...DEFAULT_PREFS, recent: [] },
      fetching: false,
      fetchedThisSession: false,
      lastFetchedAt: null
    })
    await loadPrefs(folderPath)
    if (autoFetch && branchStore.generation(folderPath) === generation) void autoFetchOnce(folderPath)
  })().finally(() => {
    if (inFlightLoads.get(folderPath) === promise) inFlightLoads.delete(folderPath)
  })
  inFlightLoads.set(folderPath, promise)
  return promise
}

/** A first load begun before this invalidation cannot satisfy it. */
async function refresh(folderPath: string): Promise<void> {
  const generation = branchStore.generation(folderPath)
  const first = inFlightLoads.get(folderPath)
  if (first) await first
  if (!branchStore.has(folderPath) || branchStore.generation(folderPath) !== generation) return
  try {
    const list = await backend.git.listBranches(folderPath)
    if (branchStore.generation(folderPath) !== generation) return
    branchStore.patch(folderPath, { list, preview: false, error: null })
  } catch (e) {
    console.error(`Failed to refresh branches for ${folderPath}:`, e)
  }
}

onRepoRefresh(refresh)
// Only opening Branches may contact a remote.
onRepoWarm((folderPath) => loadFor(folderPath, { autoFetch: false }))

// PREFS //

export function setLayout(folderPath: string, layout: BranchLayout) {
  patchPrefs(folderPath, { layout })
}

export function setSort(folderPath: string, sort: BranchSort) {
  patchPrefs(folderPath, { sort })
}

export function setShowRemote(folderPath: string, showRemote: boolean) {
  patchPrefs(folderPath, { showRemote })
}

/** Promote `name` to the front of the recents list, dedupe, cap at 10. */
export function markRecent(folderPath: string, name: string) {
  const current = branchStore.get(folderPath)
  if (!current || !name) return
  const filtered = current.prefs.recent.filter((r) => r !== name)
  const recent = [name, ...filtered].slice(0, RECENT_CAP)
  patchPrefs(folderPath, { recent })
}

// FETCH STATE //

export function fetchBranches(folderPath: string): Promise<void> {
  const generation = branchStore.generation(folderPath)
  const existing = inFlightFetches.get(folderPath)
  if (existing) return existing

  const current = branchStore.get(folderPath)
  if (!current) return Promise.resolve()

  branchStore.patch(folderPath, { fetching: true, fetchedThisSession: true })
  let promise: Promise<void>
  promise = (async () => {
    try {
      await runGitAction(folderPath, (path) => backend.git.remote(path, { kind: 'fetch', remote: null }))
      if (branchStore.generation(folderPath) !== generation) return
      branchStore.patch(folderPath, { fetching: false, fetchedThisSession: true, lastFetchedAt: Date.now() })
    } catch (e) {
      if (branchStore.generation(folderPath) === generation) {
        branchStore.patch(folderPath, { fetching: false })
      }
      throw e
    }
  })().finally(() => {
    if (inFlightFetches.get(folderPath) === promise) inFlightFetches.delete(folderPath)
  })
  inFlightFetches.set(folderPath, promise)
  return promise
}

async function autoFetchOnce(folderPath: string) {
  const current = branchStore.get(folderPath)
  if (!current || current.error || current.preview || current.fetchedThisSession) return
  try {
    await fetchBranches(folderPath)
  } catch (e) {
    console.error(`Failed to auto-fetch branches for ${folderPath}:`, e)
  }
}
