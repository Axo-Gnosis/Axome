import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { chatHostKey } from '$lib/features/chat/identity'
import { notify } from '$lib/features/notifications/state.svelte'
import { openSettingsPageFor } from '$lib/features/settings/dialog/actions'
import type { MemoryCaptureQuery, MemoryCaptureRun, MemoryCapturedFact } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf, locationKey } from '$lib/utils/location'

/** A capture run tagged with the host it ran on (`null`: this desktop). */
export type CaptureRun = MemoryCaptureRun & { host: string | null }

// The one store of capture runs in the UI; loaders and host events upsert into it.
const runs = new SvelteMap<string, CaptureRun>()
// Monotonic revision per capture key bumped by live host events and local mutations (e.g. revertFact)
// so slower in-flight `loadCaptures` RPC responses never clobber fresher state.
let liveClock = 0
const liveRevisions = new Map<string, number>()

/** Set by Review; the chat holding the run claims it (see `revealsIn`), opens its band, and clears it. */
export const reveal = $state<{ current: { hostKey: string; captureId: number } | null }>({ current: null })

/** The UI path of the folder a run belongs to. */
export function runFolder(run: CaptureRun): string {
  return locationKey(run.host, run.folderPath)
}

/** The capture id a pending Review asks this chat to reveal; `null` when it targets another chat. */
export function revealsIn(folderPath: string, sessionId: string | null): number | null {
  const target = reveal.current
  return target && sessionId !== null && target.hostKey === chatHostKey(folderPath, sessionId) ? target.captureId : null
}

export function upsertCapture(
  host: string | null,
  run: MemoryCaptureRun,
  source: 'live' | 'query' = 'live',
  queryClock = 0
): CaptureRun {
  const key = `${host ?? ''}:${run.id}`
  if (source === 'query' && (liveRevisions.get(key) ?? 0) > queryClock) {
    return runs.get(key) ?? { ...run, host }
  }
  if (source === 'live') {
    liveRevisions.set(key, ++liveClock)
  }
  const tagged = { ...run, host }
  runs.set(key, tagged)
  return tagged
}

function sorted(filter: (run: CaptureRun) => boolean): CaptureRun[] {
  return [...runs.values()].filter(filter).sort((a, b) => a.id - b.id)
}

/** Reverted facts are excluded. */
export function factCounts(run: MemoryCaptureRun): { added: number; updated: number; known: number } {
  const live = run.facts.filter((fact) => !fact.reverted)
  return {
    added: live.filter((fact) => fact.outcome === 'new').length,
    updated: live.filter((fact) => fact.outcome === 'updated').length,
    known: live.filter((fact) => fact.outcome === 'known').length
  }
}

/** `N new · N updated · N already known`; empty when there is nothing to say. */
export function countsLabel(run: MemoryCaptureRun, known = true): string {
  const counts = factCounts(run)
  return [
    counts.added && `${counts.added} new`,
    counts.updated && `${counts.updated} updated`,
    known && counts.known && `${counts.known} already known`
  ]
    .filter(Boolean)
    .join(' · ')
}

export function runSummary(run: MemoryCaptureRun): string {
  return countsLabel(run) || 'nothing new'
}

export function runTitle(run: MemoryCaptureRun): string {
  return run.title ?? 'Untitled chat'
}

/** Ended runs that found nothing stay in Settings only. */
export function isShown(run: MemoryCaptureRun): boolean {
  return run.endedAt === null || run.facts.length > 0 || run.error !== null
}

/** The action that reverts a fact; `null` when there is nothing to revert. */
export function revertLabel(fact: MemoryCapturedFact): 'Forget' | 'Undo' | null {
  if (fact.reverted || fact.outcome === 'known') return null
  return fact.outcome === 'new' ? 'Forget' : 'Undo'
}

/** Oldest first. */
export function sessionCaptures(folderPath: string, sessionId: string | null): CaptureRun[] {
  if (!sessionId) return []
  return sorted((run) => run.sessionId === sessionId && runFolder(run) === folderPath)
}

/** Newest first; every folder on the host of `hostFolder`. */
export function recentCaptures(hostFolder: string | null, bank: string | null): CaptureRun[] {
  const host = hostOf(hostFolder)
  return sorted((run) => run.host === host && (bank === null || run.bank === bank)).reverse()
}

export async function loadCaptures(hostFolder: string | null, query: MemoryCaptureQuery): Promise<void> {
  const startedAt = liveClock
  try {
    const loaded = await backend.memory.captures(query, hostFolder)
    const host = hostOf(hostFolder)
    for (const run of loaded) upsertCapture(host, run, 'query', startedAt)
  } catch (error) {
    notify.error('Load memory captures failed', getErrorMessage(error))
  }
}

/** Reload recent captures for a host after reconnect or `Resync` so in-flight runs recover if start events lagged. */
export async function refreshHostCaptures(host: string | null): Promise<void> {
  const startedAt = liveClock
  const hostFolder = host ? locationKey(host, '/') : null
  const loaded = await backend.memory.captures({ sessionId: null, bank: null, limit: 50 }, hostFolder)
  for (const run of loaded) upsertCapture(host, run, 'query', startedAt)
}

export async function revertFact(hostFolder: string | null, factId: number): Promise<void> {
  try {
    upsertCapture(hostOf(hostFolder), await backend.memory.revertFact(factId, hostFolder), 'live')
  } catch (error) {
    notify.error('Memory change failed', getErrorMessage(error))
  }
}

/** Roles on the host the run belongs to, wherever settings are open. */
export function openRoles(run: CaptureRun): void {
  openSettingsPageFor('roles', runFolder(run))
}
