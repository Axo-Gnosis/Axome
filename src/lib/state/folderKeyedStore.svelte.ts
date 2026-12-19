import { SvelteMap } from 'svelte/reactivity'

export interface FolderPollOptions {
  intervalMs: number
  tick: (folderPath: string) => void | Promise<void>
}

interface Poller {
  interval: ReturnType<typeof setInterval>
  refs: number
}

/** Create folder-keyed reactive state with refcounted polling. Keys are canonical folder paths. */
export function createFolderKeyedStore<T extends object>() {
  const entries = new SvelteMap<string, T>()
  const pollers = new Map<string, Poller>()
  // Retain generations after deletion so reopening cannot accept stale work.
  const generations = new Map<string, number>()

  function get(folderPath: string): T | undefined {
    return entries.get(folderPath)
  }

  function has(folderPath: string): boolean {
    return entries.has(folderPath)
  }

  function keys() {
    return entries.keys()
  }

  function set(folderPath: string, entry: T) {
    entries.set(folderPath, entry)
  }

  function generation(folderPath: string): number {
    return generations.get(folderPath) ?? 0
  }

  function patch(folderPath: string, patch: Partial<T>) {
    const current = entries.get(folderPath)
    if (!current) return
    const keys = Object.keys(patch) as (keyof T)[]
    if (keys.every((key) => Object.is(current[key], patch[key]))) return
    set(folderPath, { ...current, ...patch })
  }

  function startPolling(folderPath: string, options: FolderPollOptions) {
    const current = pollers.get(folderPath)
    if (current) {
      current.refs += 1
      return
    }
    const interval = setInterval(() => void options.tick(folderPath), options.intervalMs)
    pollers.set(folderPath, { interval, refs: 1 })
  }

  function stopPolling(folderPath: string) {
    const current = pollers.get(folderPath)
    if (!current) return
    current.refs -= 1
    if (current.refs > 0) return
    clearInterval(current.interval)
    pollers.delete(folderPath)
  }

  function stopAllPolling(folderPath: string) {
    const current = pollers.get(folderPath)
    if (!current) return
    clearInterval(current.interval)
    pollers.delete(folderPath)
  }

  /** Fence pending work, drop the entry and stop every poller for `folderPath`. */
  function del(folderPath: string) {
    generations.set(folderPath, generation(folderPath) + 1)
    stopAllPolling(folderPath)
    entries.delete(folderPath)
  }

  return {
    get,
    has,
    keys,
    set,
    generation,
    patch,
    startPolling,
    stopPolling,
    stopAllPolling,
    delete: del
  }
}
