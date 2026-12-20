import { untrack } from 'svelte'
import { backend } from '$lib/api/backend'
import { watchCatalog } from '$lib/features/settings/state/catalogs'
import type { ChatModelCatalog, SettingsChangedEvent } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'

type ModelState = { catalog: ChatModelCatalog | null; error: string | null }

interface Entry {
  state: ModelState
  unwatch: () => void
  /** Views showing this folder's catalog; only a held entry refetches on a change. */
  holders: number
  /** The catalog was never loaded, failed to load, or changed on the host since it was read. */
  stale: boolean
  /** JSON of `state.catalog`, so an unchanged response leaves the catalog and its readers alone. */
  json: string
  load: Promise<void> | null
  /** A change arrived during `load`. */
  again: boolean
}

export const MODELS_HINT = 'Add a provider in Settings › Providers.'

const entries = new Map<string, Entry>()

function entryOf(folderPath: string): Entry {
  let entry = entries.get(folderPath)
  if (!entry) {
    const state = $state<ModelState>({ catalog: null, error: null })
    const unwatch = watchCatalog(hostOf(folderPath), () => invalidate(folderPath, entry!))
    entry = { state, unwatch, holders: 0, stale: true, json: '', load: null, again: false }
    entries.set(folderPath, entry)
  }
  return entry
}

function fetchModels(folderPath: string, entry: Entry): Promise<void> {
  entry.stale = false
  entry.again = false
  const current = () => entries.get(folderPath) === entry
  const load = backend.chat
    .models(folderPath)
    .then(
      (catalog) => {
        if (!current()) return
        const json = JSON.stringify(catalog)
        if (json !== entry.json) {
          entry.json = json
          entry.state.catalog = catalog
        }
        entry.state.error = null
      },
      (error: unknown) => {
        if (!current()) return
        entry.stale = true
        entry.state.error = getErrorMessage(error)
      }
    )
    .then(() => {
      if (!current()) return
      entry.load = null
      // A change during the request: a shown catalog is read again, a hidden one waits for its next reader.
      if (entry.again && entry.holders > 0) return fetchModels(folderPath, entry)
      if (entry.again) entry.stale = true
    })
  entry.load = load
  return load
}

function invalidate(folderPath: string, entry: Entry): Promise<void> | void {
  if (entry.load) {
    entry.again = true
    return entry.load
  }
  if (entry.holders > 0) return fetchModels(folderPath, entry)
  entry.stale = true
}

/** The folder's catalog as last read; `holdChatModels` or `loadChatModels` is what fetches it. */
export function getChatModels(folderPath: string): ModelState {
  return entryOf(folderPath).state
}

/** Resolves once the folder's catalog is current, or its load failed (`error` is then set). */
export function loadChatModels(folderPath: string): Promise<void> {
  const entry = entryOf(folderPath)
  if (entry.load) return entry.load
  return entry.stale ? fetchModels(folderPath, entry) : Promise.resolve()
}

/**
 * Keeps the folder's catalog loaded and current while a view shows it; returns the release.
 * Safe to call from an effect: only the caller's own reads are tracked.
 */
export function holdChatModels(folderPath: string): () => void {
  const entry = entryOf(folderPath)
  entry.holders++
  untrack(() => void loadChatModels(folderPath))
  return () => {
    entry.holders--
  }
}

/** Drops the catalogs of removed folders. */
export function releaseChatModels(gone: (folderPath: string) => boolean): void {
  for (const [folderPath, entry] of entries) {
    if (!gone(folderPath)) continue
    entry.unwatch()
    entries.delete(folderPath)
  }
}

/** Settings changes affect every folder in the layer's scope. */
export function refreshChatModels(event: SettingsChangedEvent): void {
  if (event.layer === 'global') for (const [folderPath, entry] of entries) invalidate(folderPath, entry)
  else if (event.folder_path) {
    const entry = entries.get(event.folder_path)
    if (entry) invalidate(event.folder_path, entry)
  }
}
