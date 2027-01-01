import { backend } from '$lib/api/backend'
import type { ArtifactSummary, ShareHost, ShareHostStatus } from '$lib/types/backend'
import { coalesced } from '$lib/utils/coalesce'
import { hostOf } from '$lib/utils/location'

interface MachineShareCache {
  hosts: ShareHost[]
  statuses: ShareHostStatus[]
  artifacts: ArtifactSummary[]
}

const EMPTY_CACHE: MachineShareCache = { hosts: [], statuses: [], artifacts: [] }

interface HostRefresher {
  run: () => Promise<void>
  running: boolean
  runningIncludeStatuses: boolean
  pendingIncludeStatuses: boolean
}

let caches = $state.raw<Record<string, MachineShareCache>>({})
const refreshers = new Map<string, HostRefresher>()

export const sharePairForm = $state({
  input: '',
  name: '',
  shareWithFleet: false
})

function cacheKey(machineHost?: string | null): string {
  return machineHost ?? ''
}

function cacheFor(machineHost?: string | null): MachineShareCache {
  return caches[cacheKey(machineHost)] ?? EMPTY_CACHE
}

export function getShareHosts(machineHost?: string | null): ShareHost[] {
  return cacheFor(machineHost).hosts
}

export function getShareHostStatuses(machineHost?: string | null): ShareHostStatus[] {
  return cacheFor(machineHost).statuses
}

export function getSharedArtifacts(machineHost?: string | null): ArtifactSummary[] {
  return cacheFor(machineHost).artifacts
}

export function findSharedArtifact(
  id: string,
  hostId?: string | null,
  machineHost?: string | null
): ArtifactSummary | undefined {
  return cacheFor(machineHost).artifacts.find((item) => item.id === id && (hostId == null || item.hostId === hostId))
}

export function pickArtifacts(
  folderPath: string,
  query: string
): { artifactId: string; title: string; subtitle?: string }[] {
  const needle = query.trim().toLowerCase()
  return getSharedArtifacts(hostOf(folderPath))
    .filter(
      (item) =>
        !needle ||
        item.title.toLowerCase().includes(needle) ||
        item.id.toLowerCase().includes(needle) ||
        (item.project?.toLowerCase().includes(needle) ?? false)
    )
    .map((item) => ({
      artifactId: item.id,
      title: item.title,
      subtitle: item.project ? `${item.id} · ${item.project}` : item.id
    }))
}

export function recordShareHostStatus(status: ShareHostStatus, machineHost?: string | null): void {
  const key = cacheKey(machineHost)
  const prev = caches[key] ?? EMPTY_CACHE
  const existingIdx = prev.statuses.findIndex((entry) => entry.id === status.id)
  const statuses =
    existingIdx >= 0
      ? prev.statuses.map((entry, idx) => (idx === existingIdx ? status : entry))
      : [...prev.statuses, status]
  caches = { ...caches, [key]: { ...prev, statuses } }
}

async function loadMachineShares(key: string, machineHost: string | null, includeStatuses: boolean): Promise<void> {
  let nextHosts: ShareHost[]
  try {
    nextHosts = await backend.share.hosts(machineHost)
  } catch {
    return
  }
  if (nextHosts.length === 0) {
    caches = { ...caches, [key]: EMPTY_CACHE }
    return
  }
  if (!includeStatuses) {
    let nextArtifacts: ArtifactSummary[] | undefined
    try {
      nextArtifacts = await backend.share.list(null, machineHost)
    } catch {
      // Keep the previously cached artifact list if listing temporarily fails.
    }
    const prev = caches[key] ?? EMPTY_CACHE
    caches = {
      ...caches,
      [key]: {
        hosts: nextHosts,
        statuses: prev.statuses,
        artifacts: nextArtifacts ?? prev.artifacts
      }
    }
    return
  }
  const [statusesResult, listResult] = await Promise.allSettled([
    backend.share.hostsStatus(machineHost),
    backend.share.list(null, machineHost)
  ])
  const prev = caches[key] ?? EMPTY_CACHE
  caches = {
    ...caches,
    [key]: {
      hosts: nextHosts,
      statuses: statusesResult.status === 'fulfilled' ? statusesResult.value : prev.statuses,
      artifacts: listResult.status === 'fulfilled' ? listResult.value : prev.artifacts
    }
  }
}

function getRefresher(key: string): HostRefresher {
  const existing = refreshers.get(key)
  if (existing) return existing
  const machineHost = key === '' ? null : key
  const refresher: HostRefresher = {
    running: false,
    runningIncludeStatuses: false,
    pendingIncludeStatuses: false,
    run: coalesced(async () => {
      const includeStatuses = refresher.pendingIncludeStatuses
      refresher.pendingIncludeStatuses = false
      refresher.running = true
      refresher.runningIncludeStatuses = includeStatuses
      try {
        await loadMachineShares(key, machineHost, includeStatuses)
      } finally {
        refresher.running = false
        refresher.runningIncludeStatuses = false
      }
    })
  }
  refreshers.set(key, refresher)
  return refresher
}

export function refreshSharesFor(
  machineHost: string | null = null,
  opts?: { includeStatuses?: boolean }
): Promise<void> {
  const key = cacheKey(machineHost)
  const refresher = getRefresher(key)
  const wantStatuses =
    opts?.includeStatuses ??
    (machineHost === null ||
      refresher.runningIncludeStatuses ||
      refresher.pendingIncludeStatuses ||
      (caches[key]?.statuses.length ?? 0) > 0)
  if (wantStatuses) refresher.pendingIncludeStatuses = true
  return refresher.run()
}

export function refreshShares(opts?: { includeStatuses?: boolean }): Promise<void> {
  return refreshSharesFor(null, opts)
}

export function ensureRemoteShares(machineHost: string, opts?: { includeStatuses?: boolean }): void {
  const key = cacheKey(machineHost)
  const wantStatuses = opts?.includeStatuses ?? false
  const cached = Object.hasOwn(caches, key) ? caches[key] : undefined
  const refresher = refreshers.get(key)
  const statusesInFlight = refresher?.running && (refresher.runningIncludeStatuses || refresher.pendingIncludeStatuses)
  if (!cached) {
    if (refresher?.running && (!wantStatuses || statusesInFlight)) return
    void refreshSharesFor(machineHost, { includeStatuses: wantStatuses })
    return
  }
  if (wantStatuses && cached.hosts.length > 0 && cached.statuses.length === 0 && !statusesInFlight) {
    void refreshSharesFor(machineHost, { includeStatuses: true })
  }
}

export function recoverShares(host: string | null): Promise<void> {
  if (host !== null && !Object.hasOwn(caches, host)) return Promise.resolve()
  return refreshSharesFor(host)
}

export function initSharingState(): () => void {
  let disposed = false
  const listener = backend.share.onChanged((server) => {
    if (disposed) return
    void recoverShares(server)
  })

  void refreshShares()

  return () => {
    disposed = true
    listener.then((unsubscribe) => unsubscribe()).catch(() => {})
  }
}
