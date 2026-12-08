// Axo journal history cached on the folder's owning host.

import { untrack } from 'svelte'
import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import type { Unsubscribe } from '$lib/api/transport'
import type { SessionIndexSnapshot } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { normalizeAbsolutePath } from '$lib/utils/paths'

interface SessionIndexEntry {
  snapshot: SessionIndexSnapshot | null
  loading: boolean
  error: string | null
}

type Load = 'cache' | 'refresh' | 'changed'

interface FolderObservation {
  refs: number
  refreshRefs: number
  cacheDone: boolean
  revision: number
  pending: Set<Load>
  mutating: number
}

const MAX_INDEX_LOADS = 4
const EMPTY: SessionIndexEntry = { snapshot: null, loading: true, error: null }
const entries = new SvelteMap<string, SessionIndexEntry>()
const observations = new Map<string, FolderObservation>()
const queued = new Set<string>()
const inFlight = new Set<string>()
let subscription: Promise<Unsubscribe> | null = null

export function getSessionIndex(folderPath: string): SessionIndexEntry {
  return entries.get(normalizeAbsolutePath(folderPath)) ?? EMPTY
}

function beginRequest(folder: string, observation: FolderObservation): () => boolean {
  const revision = ++observation.revision
  return () => observations.get(folder) === observation && observation.revision === revision
}

function setError(folder: string, error: unknown): void {
  entries.set(folder, { ...(entries.get(folder) ?? EMPTY), loading: false, error: getErrorMessage(error) })
}

function listen(): Promise<Unsubscribe> {
  if (subscription) return subscription
  const listening = Promise.resolve().then(() =>
    backend.sessionIndex.onChanged(({ folderPath }) => {
      if (subscription !== listening) return
      const folder = normalizeAbsolutePath(folderPath)
      const observation = observations.get(folder)
      if (observation) enqueue(folder, observation, 'changed')
    })
  )
  subscription = listening
  void listening.catch(() => {
    if (subscription === listening) subscription = null
  })
  return listening
}

async function load(folder: string, observation: FolderObservation, kind: Load): Promise<void> {
  const current = beginRequest(folder, observation)
  try {
    const snapshot = await (kind === 'refresh'
      ? backend.sessionIndex.refresh(folder)
      : backend.sessionIndex.get(folder))
    if (current()) {
      entries.set(folder, {
        snapshot,
        error: snapshot.error,
        loading:
          kind === 'cache' &&
          observation.refreshRefs > 0 &&
          snapshot.lastRefreshedAt === null &&
          snapshot.error === null
      })
    }
  } catch (error) {
    if (current()) setError(folder, error)
  } finally {
    if (kind === 'cache' && observations.get(folder) === observation) {
      observation.cacheDone = true
      if (observation.refreshRefs > 0) refresh(folder, observation)
    }
  }
}

function drainLoads(): void {
  for (const folder of queued) {
    if (inFlight.size >= MAX_INDEX_LOADS) return
    const observation = observations.get(folder)
    if (!observation || inFlight.has(folder) || observation.mutating > 0) continue
    const pending = observation.pending
    const kind = pending.has('cache') ? 'cache' : pending.has('refresh') ? 'refresh' : 'changed'
    pending.delete(kind)
    queued.delete(folder)
    inFlight.add(folder)
    void load(folder, observation, kind).finally(() => {
      inFlight.delete(folder)
      if (observations.get(folder) === observation && pending.size > 0) queued.add(folder)
      drainLoads()
    })
  }
}

function enqueue(folder: string, observation: FolderObservation, kind: Load): void {
  observation.pending.add(kind)
  queued.add(folder)
  drainLoads()
}

function refresh(folder: string, observation: FolderObservation): void {
  // Subscribe before a refresh that can finish quickly; changes only re-read the cache.
  const revision = observation.revision
  void listen().then(
    () => {
      if (observations.get(folder) === observation) enqueue(folder, observation, 'refresh')
    },
    (error) => {
      if (observations.get(folder) === observation && observation.revision === revision) setError(folder, error)
    }
  )
}

function observeFolder(path: string, shouldRefresh: boolean): () => void {
  const folder = normalizeAbsolutePath(path)
  const observation = observations.get(folder)
  if (observation) {
    observation.refs++
    if (shouldRefresh) {
      const hadRefresh = observation.refreshRefs++ > 0
      // Upgrade a cache-only observer once its initial cache read has settled.
      if (!hadRefresh && observation.cacheDone) refresh(folder, observation)
    }
  } else {
    const first: FolderObservation = {
      refs: 1,
      refreshRefs: shouldRefresh ? 1 : 0,
      cacheDone: false,
      revision: 0,
      pending: new Set(),
      mutating: 0
    }
    observations.set(folder, first)
    void listen()
    enqueue(folder, first, 'cache')
  }

  let released = false
  return () => {
    if (released) return
    released = true
    const current = observations.get(folder)
    if (!current) return
    if (shouldRefresh) {
      if (--current.refreshRefs === 0) current.pending.delete('refresh')
    }
    if (--current.refs > 0) return
    observations.delete(folder)
    queued.delete(folder)
    entries.delete(folder)
    if (observations.size > 0 || !subscription) return
    const listening = subscription
    subscription = null
    void listening.then((unsubscribe) => unsubscribe()).catch(() => {})
  }
}

/** Observe history without claiming project focus. The last release drops queued work and fences replies. */
export function activateSessionsFolder(path: string): () => void {
  return observeFolder(path, true)
}

/** Read cached SQLite history and listen to changes without scanning journals on disk. */
export function observeSessionsCache(path: string): () => void {
  return observeFolder(path, false)
}

/** Refresh every observed folder `affects` selects (settings, Nix and environment changes). */
export function refreshLoadedSessionIndexes(affects: (folderPath: string) => boolean): void {
  for (const [folder, observation] of observations) {
    if (observation.refreshRefs > 0 && affects(folder)) refresh(folder, observation)
  }
}

async function mutateSessionIndex(
  path: string,
  mutate: (folder: string) => Promise<SessionIndexSnapshot>
): Promise<void> {
  const folder = normalizeAbsolutePath(path)
  const observation = observations.get(folder)
  const current = observation && beginRequest(folder, observation)
  if (observation) observation.mutating++
  try {
    const snapshot = await mutate(folder)
    if (current?.()) entries.set(folder, { snapshot, loading: false, error: snapshot.error })
  } finally {
    if (observation) {
      observation.mutating--
      // A cache read fenced by a concurrent mutation must eventually see the committed state.
      if (observations.get(folder) === observation) enqueue(folder, observation, 'changed')
    }
  }
}

/** Archive or unarchive an indexed session and apply the updated snapshot immediately. */
export function setSessionArchived(path: string, sessionId: string, archived: boolean): Promise<void> {
  return mutateSessionIndex(path, (folder) => backend.sessionIndex.setArchived(folder, sessionId, archived))
}

/** Pin or unpin an indexed session and apply the updated snapshot immediately. */
export function setSessionPinned(path: string, sessionId: string, pinned: boolean): Promise<void> {
  return mutateSessionIndex(path, (folder) => backend.sessionIndex.setPinned(folder, sessionId, pinned))
}

/** Drop invalid history and fence pending reads without releasing the local observers. */
export function invalidateSessionIndexes(affects: (folderPath: string) => boolean): void {
  untrack(() => {
    for (const [folder, observation] of observations) {
      if (!affects(folder)) continue
      observations.set(folder, {
        refs: observation.refs,
        refreshRefs: observation.refreshRefs,
        cacheDone: true,
        revision: 0,
        pending: new Set(),
        mutating: 0
      })
      queued.delete(folder)
      entries.set(folder, { snapshot: null, loading: false, error: null })
    }
  })
}
