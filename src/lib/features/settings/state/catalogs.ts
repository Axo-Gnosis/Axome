import type { Host } from '$lib/features/machines/hostFeed.svelte'

type Refresh = () => void | Promise<void>

// Models and extensions affect the same views. One subscription in AppShell and
// one invalidation path, whether a notice arrived or may have been missed.
const readers = new Map<Host, Set<Refresh>>()
const scheduled = new Map<Host, Promise<void>>()

export function watchCatalog(host: Host, refresh: Refresh): () => void {
  const group = readers.get(host) ?? new Set<Refresh>()
  readers.set(host, group)
  group.add(refresh)
  return () => {
    group.delete(refresh)
    if (!group.size) readers.delete(host)
  }
}

export function catalogHosts() {
  return readers.keys()
}

/** Fold simultaneous notices, not changes arriving during a read. */
export function refreshCatalogs(host: Host): Promise<void> {
  const pending = scheduled.get(host)
  if (pending) return pending
  const pass = Promise.resolve().then(async () => {
    scheduled.delete(host)
    await Promise.all(Array.from(readers.get(host) ?? [], (refresh) => refresh()))
  })
  scheduled.set(host, pass)
  return pass
}
