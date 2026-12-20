import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import type { Machine, MachineStatus } from '$lib/types/backend'
import { getErrorMessage, logClientError } from '$lib/utils/client-error'
import { locationKey, parseWorkspaceLink, splitLocation, type HostId } from '$lib/utils/location'

export type MachineView = Machine & MachineStatus

let inventory = $state.raw<Machine[] | null>(null)
let statuses = $state<Record<HostId, MachineStatus>>({})
let loadError = $state('')
let loading: Promise<void> | undefined
let revision = 0
// Labels only: navigation awaits `backend.chats.home`, which validates and creates the folder.
const homes = new SvelteMap<HostId | null, string>()
const homeReads = new Map<HostId | null, number>()
let homeRevision = 0

const views = $derived(
  (inventory ?? []).map((machine): MachineView => ({
    ...machine,
    ...(statuses[machine.id] ?? { state: 'idle', lastError: null, route: null })
  }))
)

export function getMachines(): MachineView[] {
  return views
}

export function machineInventory() {
  return inventory
}

export function machineLoadError() {
  return loadError
}

/** The local service is connected and, for a machine, its route is up. */
export function isMachineConnected(host: HostId | null): boolean {
  return (
    (getHostConnection() ?? 'connected') === 'connected' &&
    (host === null || views.some(({ id, state }) => id === host && state === 'connected'))
  )
}

export function chatsHomeLabel(host: HostId | null): string | null {
  return homes.get(host) ?? null
}

function refreshHome(host: HostId | null) {
  const current = ++homeRevision
  homeReads.set(host, current)
  backend.chats
    .home(host)
    .then((path) => {
      if (homeReads.get(host) === current) homes.set(host, path)
    })
    .catch((error) => logClientError('Failed to read the chats home', { host, error }))
}

export function machineName(host: HostId | null): string {
  if (host === null) return 'This Machine'
  return inventory?.find(({ id }) => id === host)?.name ?? 'Unknown Machine'
}

/** Display only: never route by a formatted label. */
export function displayLocation(key: string): string {
  const { host, path } = splitLocation(key)
  return host ? `${machineName(host)}:${path}` : path
}

export function resolveMachine(nameOrId: string): HostId | null {
  if (/^[a-f0-9]{64}$/i.test(nameOrId)) return nameOrId.toLowerCase()
  return inventory?.find(({ name }) => name === nameOrId)?.id ?? null
}

export async function resolveWorkspaceLink(raw: string): Promise<string> {
  const link = parseWorkspaceLink(raw)
  if (!link) throw new Error('Invalid machine link')
  return resolveLaunchPath(locationKey(link.host, link.path))
}

/** Resolve a machine name in an already decoded location. */
export async function resolveLaunchPath(key: string): Promise<string> {
  const { host, path } = splitLocation(key)
  if (!host) return path
  if (!inventory) await (loading ?? refreshMachines())
  const id = resolveMachine(host)
  if (!id) throw new Error('Unknown machine. Check the name in Settings → Machines.')
  return locationKey(id, path)
}

export function refreshMachines(): Promise<void> {
  const current = ++revision
  loading = backend.machines
    .list()
    .then((machines) => {
      if (revision !== current) return
      inventory = machines
      loadError = ''
    })
    .catch((error) => {
      if (revision !== current) return
      loadError = getErrorMessage(error)
      logClientError('Failed to list machines', { error })
    })
  return loading
}

/** One inventory and status feed per app shell, even with the sidebar closed. */
export function initMachines(): () => void {
  let disposed = false
  let online = new Set<HostId | null>()
  // Refresh a host's Home label each time it (re)connects.
  const stopHomes = $effect.root(() => {
    $effect(() => {
      const next = new Set([null, ...views.map(({ id }) => id)].filter(isMachineConnected))
      for (const host of next) if (!online.has(host)) refreshHome(host)
      online = next
    })
  })
  const listeners = [
    backend.machines.onChanged(() => {
      if (!disposed) void refreshMachines()
    }),
    backend.machines.onStatus(({ host, status }) => {
      if (!disposed) statuses[host] = status
    }),
    backend.settings.onChanged(({ layer }) => {
      if (!disposed && layer === 'global' && isMachineConnected(null)) refreshHome(null)
    })
  ]
  void Promise.allSettled(listeners).then(() => {
    if (disposed) return
    statuses = { ...backend.machines.statuses() }
    void refreshMachines()
  })
  return () => {
    disposed = true
    revision++
    loading = undefined
    stopHomes()
    homeReads.clear()
    homes.clear()
    for (const listener of listeners) void listener.then((stop) => stop()).catch(() => {})
  }
}
