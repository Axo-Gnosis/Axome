import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import type { Machine, MachineStatus } from '$lib/types/backend'
import { getErrorMessage, logClientError } from '$lib/utils/client-error'
import { coalesced } from '$lib/utils/coalesce'
import {
  editableLocation as formatEditableLocation,
  hostOf,
  locationKey,
  parseWorkspaceLink,
  shortPath,
  splitLocation,
  type HostId
} from '$lib/utils/location'
import { editableHost, machineLabels, resolveHost } from './identity'

export type MachineView = Machine & MachineStatus

let inventory = $state.raw<Machine[] | null>(null)
let statuses = $state<Record<HostId, MachineStatus>>({})
let loadError = $state('')
let loading: Promise<void> | undefined
let inventoryRequest: symbol | undefined
const labels = $derived(machineLabels(inventory ?? []))
const detailReaders = new Set<() => Promise<void>>()
// Labels only: navigation awaits `backend.chats.home`, which validates and creates the folder.
const homes = new SvelteMap<HostId | null, string>()
// Each machine's user home, for writing paths as `~/…`.
const userHomes = new SvelteMap<HostId | null, string>()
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

export function isSpaceFolder(folderPath: string): boolean {
  return chatsHomeLabel(hostOf(folderPath)) === folderPath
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
  backend.folders
    .home(host)
    .then((path) => {
      if (homeReads.get(host) === current) userHomes.set(host, splitLocation(path).path)
    })
    .catch((error) => logClientError('Failed to read the user home', { host, error }))
}

export function machineName(host: HostId | null): string {
  if (host === null) return 'This Machine'
  return labels.get(host) ?? 'Unknown Machine'
}

/** Display only: never route by a formatted label. */
export function displayLocation(key: string): string {
  const { host, path } = splitLocation(key)
  return host ? `${machineName(host)}:${path}` : path
}

/** Display only: the folder's name and what leads to it, as `~/Projects/` + `axome`, naming another machine. */
export function shortLocation(key: string): { prefix: string; name: string } {
  const { host, path } = splitLocation(key)
  const { prefix, name } = shortPath(path, userHomes.get(host) ?? null)
  return { prefix: host ? `${machineName(host)}:${prefix}` : prefix, name }
}

/** Edit a location using a unique machine name when available, falling back to the full host ID. */
export function editableLocation(key: string): string {
  return formatEditableLocation(key, (host) => editableHost(inventory ?? [], host))
}

export function resolveMachine(nameOrId: string): HostId | null {
  return resolveHost(inventory ?? [], nameOrId)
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
  if (!id) throw new Error('Unknown or ambiguous machine name. Use the full machine ID from Settings → Machines.')
  return locationKey(id, path)
}

const readInventory = coalesced(async () => {
  const current = inventoryRequest
  if (!current) return
  try {
    const machines = await backend.machines.list()
    if (inventoryRequest !== current) return
    const ids = new Set(machines.map(({ id }) => id))
    backend.machines.setInventory(ids)
    statuses = backend.machines.statuses()
    for (const host of homeReads.keys()) {
      if (host !== null && !ids.has(host)) {
        homeReads.delete(host)
        homes.delete(host)
        userHomes.delete(host)
      }
    }
    inventory = machines
    loadError = ''
  } catch (error) {
    if (inventoryRequest !== current) return
    loadError = getErrorMessage(error)
    logClientError('Failed to list machines', { error })
  }
})

export function refreshMachines(): Promise<void> {
  inventoryRequest = Symbol()
  loading = readInventory()
  return loading
}

/** Only a mounted native settings page needs membership, devices and service details. */
export function onMachineDetailsChanged(refresh: () => Promise<void>): () => void {
  detailReaders.add(refresh)
  return () => detailReaders.delete(refresh)
}

export async function recoverMachines(): Promise<void> {
  await Promise.all([refreshMachines(), ...Array.from(detailReaders, (refresh) => refresh())])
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
      if (!disposed) void recoverMachines()
    }),
    backend.machines.onStatus(({ host, status }) => {
      if (!disposed && labels.has(host)) statuses[host] = status
    }),
    backend.settings.onChanged(({ layer }) => {
      if (!disposed && layer === 'global' && isMachineConnected(null)) refreshHome(null)
    })
  ]
  void Promise.allSettled(listeners).then(() => {
    if (disposed) return
    void refreshMachines()
  })
  return () => {
    disposed = true
    inventoryRequest = undefined
    loading = undefined
    stopHomes()
    homeReads.clear()
    homes.clear()
    for (const listener of listeners) void listener.then((stop) => stop()).catch(() => {})
  }
}
