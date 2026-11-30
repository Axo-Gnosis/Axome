// Axo journal history cached on the folder's owning host.
//
// Activation reads the cache, then asks the host to refresh it; the host
// announces completed refreshes through one shared `sessions-changed`
// subscription, which only ever re-reads the cache.

import { untrack } from 'svelte'
import { backend } from '$lib/api/backend'
import type { Unsubscribe } from '$lib/api/transport'
import { createFolderKeyedStore } from '$lib/state/folderKeyedStore.svelte'
import type { SessionIndexSnapshot } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { normalizeAbsolutePath } from '$lib/utils/paths'

interface SessionIndexEntry {
  snapshot: SessionIndexSnapshot | null
  loading: boolean
  error: string | null
}

interface FolderObservation {
  refs: number
  request?: symbol
  reread?: { trailing: boolean }
}

const EMPTY: SessionIndexEntry = { snapshot: null, loading: false, error: null }
const store = createFolderKeyedStore<SessionIndexEntry>()
const observations = new Map<string, FolderObservation>()
let subscription: Promise<Unsubscribe> | null = null

export function getSessionIndex(folderPath: string): SessionIndexEntry {
  return store.get(normalizeAbsolutePath(folderPath)) ?? EMPTY
}

/** Latest request wins, and replies from an evicted observation can never restore it. */
function beginRequest(folderPath: string, observation: FolderObservation): () => boolean {
  const request = Symbol()
  observation.request = request
  return () => observations.get(folderPath) === observation && observation.request === request
}

async function load(folderPath: string, observation: FolderObservation, refresh: boolean): Promise<void> {
  const current = beginRequest(folderPath, observation)
  // Event-driven re-reads of a cached snapshot stay silent: flagging them would flicker
  // the history on every store write while an agent runs. Callers may run inside an
  // effect; reading the store there would re-trigger it.
  untrack(() => {
    const entry = store.get(folderPath) ?? EMPTY
    if (refresh || !entry.snapshot) store.set(folderPath, { ...entry, loading: true })
  })
  try {
    const snapshot = await (refresh ? backend.sessionIndex.refresh(folderPath) : backend.sessionIndex.get(folderPath))
    if (current()) store.set(folderPath, { snapshot, loading: false, error: snapshot.error })
  } catch (error) {
    if (current()) store.patch(folderPath, { loading: false, error: getErrorMessage(error) })
  }
}

/** One refresh can announce many changes: keep one re-read in flight plus one trailing read. */
function reread(folderPath: string, observation: FolderObservation): void {
  if (observation.reread) {
    observation.reread.trailing = true
    return
  }
  const pending = { trailing: false }
  observation.reread = pending
  void load(folderPath, observation, false).finally(() => {
    observation.reread = undefined
    if (pending.trailing && observations.get(folderPath) === observation) reread(folderPath, observation)
  })
}

function listen(): Promise<Unsubscribe> {
  if (subscription) return subscription
  const listening = backend.sessionIndex.onChanged(({ folderPath }) => {
    if (subscription !== listening) return
    const key = normalizeAbsolutePath(folderPath)
    const observation = observations.get(key)
    if (observation) reread(key, observation)
  })
  subscription = listening
  return listening
}

function initialize(folderPath: string, observation: FolderObservation): void {
  // Read the cache immediately, but subscribe before starting a refresh that can finish quickly.
  const listening = listen()
  void Promise.all([load(folderPath, observation, false), listening]).then(
    () => {
      if (observations.get(folderPath) === observation) void load(folderPath, observation, true)
    },
    (error) => {
      if (observations.get(folderPath) === observation) store.patch(folderPath, { error: getErrorMessage(error) })
    }
  )
}

/** Keep a local session index current while observed, without taking a host folder claim. */
export function activateSessionsFolder(path: string): () => void {
  const folderPath = normalizeAbsolutePath(path)
  const observation = observations.get(folderPath)
  if (observation) {
    observation.refs++
  } else {
    const first = { refs: 1 }
    observations.set(folderPath, first)
    initialize(folderPath, first)
  }

  let released = false
  return () => {
    if (released) return
    released = true
    const current = observations.get(folderPath)
    if (!current || --current.refs > 0) return
    observations.delete(folderPath)
    store.delete(folderPath)
    if (observations.size > 0 || !subscription) return
    const listening = subscription
    subscription = null
    void listening.then((unsubscribe) => unsubscribe()).catch(() => {})
  }
}

/** Refresh every observed folder `affects` selects (settings, Nix and environment changes). */
export function refreshLoadedSessionIndexes(affects: (folderPath: string) => boolean): void {
  for (const [folderPath, observation] of observations) {
    if (affects(folderPath)) void load(folderPath, observation, true)
  }
}

/** Archive or unarchive an indexed session and apply the updated snapshot immediately. */
export async function setSessionArchived(path: string, sessionId: string, archived: boolean): Promise<void> {
  const folderPath = normalizeAbsolutePath(path)
  const observation = observations.get(folderPath)
  const current = observation && beginRequest(folderPath, observation)
  try {
    const snapshot = await backend.sessionIndex.setArchived(folderPath, sessionId, archived)
    if (current?.()) store.set(folderPath, { snapshot, loading: false, error: snapshot.error })
  } catch (error) {
    if (current?.()) store.patch(folderPath, { loading: false })
    throw error
  }
}

/** Drop invalid history and fence pending reads without releasing the local observers. */
export function invalidateSessionIndexes(affects: (folderPath: string) => boolean): void {
  for (const [folderPath, { refs }] of observations) {
    if (!affects(folderPath)) continue
    observations.set(folderPath, { refs })
    store.delete(folderPath)
  }
}
