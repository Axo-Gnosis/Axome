import { backend } from '$lib/api/backend'
import type { CommitDetail } from '$lib/types/backend'
import { SvelteMap } from 'svelte/reactivity'

export type CommitDetails = ReturnType<typeof createCommitDetails>

/** A commit can receive hover, focus and a click before the first read lands. */
export function createCommitDetails(folderPath: string) {
  const values = new SvelteMap<string, CommitDetail>()
  const pending = new Map<string, Promise<CommitDetail | null>>()
  function load(hash: string): Promise<CommitDetail | null> {
    const cached = values.get(hash)
    if (cached) return Promise.resolve(cached)
    const reading = pending.get(hash)
    if (reading) return reading
    const request = backend.git
      .getCommitDetail(folderPath, hash)
      .then((detail) => {
        if (detail && pending.get(hash) === request) values.set(hash, detail)
        return detail
      })
      .finally(() => {
        if (pending.get(hash) === request) pending.delete(hash)
      })
    pending.set(hash, request)
    return request
  }
  return {
    load,
    get: (hash: string) => values.get(hash) ?? null,
    prefetch(hash: string) {
      void load(hash).catch((error) => console.warn('Commit detail failed:', error))
    },
    retain(hashes: Set<string>) {
      for (const hash of values.keys()) if (!hashes.has(hash)) values.delete(hash)
      for (const hash of pending.keys()) if (!hashes.has(hash)) pending.delete(hash)
    }
  }
}
