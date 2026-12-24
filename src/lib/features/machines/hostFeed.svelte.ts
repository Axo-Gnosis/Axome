import type { Unsubscribe } from '$lib/api/client'
import { logClientError } from '$lib/utils/client-error'
import { getMachines, isMachineConnected, machineInventory } from './state.svelte'

export type Host = string | null
export type RefreshReason = 'reconnect' | 'resync'
export interface HostFeed {
  refresh(host: Host, reason?: RefreshReason): Promise<void>
  disconnect(host?: Host): void
  dispose(): void
}

let feedVersion = 0

export function nextFeedVersion(): number {
  return ++feedVersion
}

type Read = { connected: boolean; successful?: boolean; queued?: boolean; pending?: Promise<void> }

/** A routed read dials the peer. Discovery and Connected need the same snapshot, in either order. */
export function createHostFeed<T>({
  label,
  source,
  publish,
  unavailable,
  forget
}: {
  label: string
  source: {
    list(host: Host): Promise<T>
    onChanged(handler: (host: Host) => void): Promise<Unsubscribe>
  }
  publish(host: Host, snapshot: T): void
  unavailable?(host: Host): void
  forget(host: Host): void
}): HostFeed {
  const reads = new Map<Host, Read>()
  let unsubscribe: Unsubscribe | undefined
  let stopInventory: Unsubscribe | undefined
  let disposed = false

  function refresh(host: Host, reason?: RefreshReason): Promise<void> {
    const read = reads.get(host)
    if (!read) return Promise.resolve()
    if (reason === 'reconnect' && (read.successful || read.pending)) return read.pending ?? Promise.resolve()
    read.queued = true
    if (!read.pending) {
      read.pending = Promise.resolve().then(() => drain(host, read))
      // Report once per failed read, not once per change notice that joined it.
      void read.pending.catch((error) => logClientError(`${label} refresh failed`, { host, error }))
    }
    return read.pending
  }

  async function drain(host: Host, read: Read) {
    try {
      while (reads.get(host) === read && read.queued) {
        read.queued = false
        const cold = !read.connected
        let snapshot: T
        try {
          snapshot = await source.list(host)
        } catch (error) {
          if (reads.get(host) !== read) return
          unavailable?.(host)
          read.successful = false
          // Connected raced a failed dial. Retry once on the now-live connection.
          if (cold && read.connected) read.queued = true
          if (!read.queued) throw error
          logClientError(`${label} refresh failed`, { host, error })
          continue
        }
        if (reads.get(host) !== read) return
        read.successful = true
        publish(host, snapshot)
      }
    } finally {
      read.pending = undefined
    }
  }

  // Replace the slot on loss so a redial never waits for or publishes the old reply.
  function disconnect(host?: Host) {
    for (const id of host === undefined ? reads.keys() : [host]) {
      if (!reads.has(id)) continue
      reads.set(id, { connected: false })
      unavailable?.(id)
    }
  }

  function remove(host: Host) {
    reads.delete(host)
    unavailable?.(host)
    forget(host)
  }

  function discover(host: Host, connected: boolean, idle = false) {
    const read = reads.get(host)
    // Removal and re-add may leave the same ID in the list with no dialer.
    // Only the first read starts a route; Unreachable has its own server retry.
    if (!read || (idle && !read.pending && read.successful === undefined)) {
      reads.set(host, { connected })
      void refresh(host)
    } else if (!read.connected && connected) {
      // Host lists need a live route, not a restored folder claim.
      read.connected = true
      void refresh(host, 'reconnect')
    }
  }

  function syncInventory() {
    const online = isMachineConnected(null)
    discover(null, online)
    if (!machineInventory()) return
    const machines = getMachines()
    const ids = new Set(machines.map(({ id }) => id))
    for (const host of reads.keys()) if (host !== null && !ids.has(host)) remove(host)
    for (const { id, state } of machines) discover(id, state === 'connected', online && state === 'idle')
  }

  // Subscribe before taking the first snapshot, even for the local host.
  async function start() {
    try {
      unsubscribe = await source.onChanged((host) => void refresh(host))
    } catch (error) {
      logClientError(`${label} listener failed`, { error })
    }
    if (disposed) return unsubscribe?.()
    stopInventory = $effect.root(() => {
      $effect(syncInventory)
    })
  }
  void start()

  function dispose() {
    if (disposed) return
    disposed = true
    unsubscribe?.()
    stopInventory?.()
    for (const host of reads.keys()) remove(host)
  }

  return { refresh, disconnect, dispose }
}
