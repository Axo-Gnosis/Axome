import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getGitSummary } from '$lib/features/git/state.svelte'
import {
  createHostFeed,
  nextFeedVersion,
  type Host,
  type HostFeed,
  type RefreshReason
} from '$lib/features/machines/hostFeed.svelte'
import { isMachineConnected, isSpaceFolder } from '$lib/features/machines/state.svelte'
import type { ProjectRow } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'

const COLLAPSED_KEY = 'axome:collapsed-projects:v1'

const lists = new SvelteMap<Host, ProjectRow[]>()
const versions = new SvelteMap<Host, number>()
const rows = $derived([...lists.values()].flat())
let feed: HostFeed | undefined

/** Last brief Git branch read per folder, for non-default branches on chats and the empty stage. */
const branches = new SvelteMap<string, string | null>()
const reading = new Set<string>()
const hostGenerations = new Map<Host, number>()

function hostGeneration(host: Host): number {
  return hostGenerations.get(host) ?? 0
}

function loadCollapsed(): string[] {
  try {
    const raw = globalThis.localStorage?.getItem(COLLAPSED_KEY)
    const parsed = raw ? JSON.parse(raw) : null
    return Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === 'string') : []
  } catch {
    return []
  }
}

const collapsed = new SvelteSet<string>(loadCollapsed())

function saveCollapsed(): void {
  try {
    globalThis.localStorage?.setItem(COLLAPSED_KEY, JSON.stringify([...collapsed]))
  } catch {
    // Ignore storage quota or private-mode errors.
  }
}

export function isProjectCollapsed(key: string): boolean {
  return collapsed.has(key)
}

export function setProjectCollapsed(key: string, next: boolean): void {
  if (collapsed.has(key) === next) return
  if (next) collapsed.add(key)
  else collapsed.delete(key)
  saveCollapsed()
}

export function toggleProjectCollapsed(key: string): void {
  setProjectCollapsed(key, !collapsed.has(key))
}

export function getProjectRows(): readonly ProjectRow[] {
  return rows
}

export function getProjectListVersion(host: Host): number {
  return versions.get(host) ?? 0
}

export function refreshProjectLists(host: Host, reason?: RefreshReason): Promise<void> {
  return feed?.refresh(host, reason) ?? Promise.resolve()
}

export function markProjectListsDisconnected(host?: Host): void {
  feed?.disconnect(host)
}

export function getProjectBranch(folderPath: string, preferSummary = false): string | null {
  if (isSpaceFolder(folderPath)) return null
  if (preferSummary) {
    const s = getGitSummary(folderPath)
    if (s) return s.is_repo ? s.branch : null
  }
  return branches.get(folderPath) ?? null
}

export function ensureProjectBrief(folderPath: string, force = false): void {
  if (isSpaceFolder(folderPath)) return
  if ((!force && branches.has(folderPath)) || reading.has(folderPath)) return
  const host = hostOf(folderPath)
  if (!isMachineConnected(host)) return
  const gen = hostGeneration(host)
  reading.add(folderPath)
  void backend.git
    .getBrief(folderPath)
    .then((brief) => {
      if (hostGeneration(host) !== gen) return
      branches.set(folderPath, brief.is_repo ? brief.branch : null)
    })
    .catch(() => {})
    .finally(() => {
      if (hostGeneration(host) === gen) reading.delete(folderPath)
    })
}

export function refreshProjectBriefs(folders: readonly string[]): void {
  for (const folder of folders) ensureProjectBrief(folder, true)
}

function clearProjectBriefs(host?: Host): void {
  if (host === undefined) {
    branches.clear()
    reading.clear()
    return
  }
  for (const path of [...branches.keys()]) if (hostOf(path) === host) branches.delete(path)
  for (const path of [...reading]) if (hostOf(path) === host) reading.delete(path)
}

export function initProjectLists(): { dispose(): void } {
  feed?.dispose()
  feed = createHostFeed({
    label: 'Project list',
    source: backend.projects,
    publish: (host, list) => {
      lists.set(host, list)
      versions.set(host, nextFeedVersion())
    },
    forget: (host) => {
      lists.delete(host)
      versions.delete(host)
      hostGenerations.set(host, hostGeneration(host) + 1)
      clearProjectBriefs(host)
    }
  })
  return feed
}
