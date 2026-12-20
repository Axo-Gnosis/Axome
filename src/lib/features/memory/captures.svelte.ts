import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { chatHostKey } from '$lib/features/chat/identity'
import { notify } from '$lib/features/notifications/state.svelte'
import { openSettingsPageFor } from '$lib/features/settings/dialog/actions'
import type { MemoryCaptureQuery, MemoryCaptureRun, MemoryCapturedFact } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf, locationKey } from '$lib/utils/location'

/** A capture run tagged with the host it ran on (`null`: this desktop). */
export type CaptureRun = MemoryCaptureRun & { server: string | null }

// The one store of capture runs in the UI; loaders and host events upsert into it.
const runs = new SvelteMap<string, CaptureRun>()

/** Set by Review; the chat holding the run claims it (see `revealsIn`), opens its band, and clears it. */
export const reveal = $state<{ current: { hostKey: string; captureId: number } | null }>({ current: null })

/** The UI path of the folder a run belongs to. */
export function runFolder(run: CaptureRun): string {
  return locationKey(run.server, run.folderPath)
}

/** The capture id a pending Review asks this chat to reveal; `null` when it targets another chat. */
export function revealsIn(folderPath: string, sessionId: string | null): number | null {
  const target = reveal.current
  return target && sessionId !== null && target.hostKey === chatHostKey(folderPath, sessionId) ? target.captureId : null
}

export function upsertCapture(server: string | null, run: MemoryCaptureRun): CaptureRun {
  const tagged = { ...run, server }
  runs.set(`${server ?? ''}:${run.id}`, tagged)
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
  const server = hostOf(hostFolder)
  return sorted((run) => run.server === server && (bank === null || run.bank === bank)).reverse()
}

export async function loadCaptures(hostFolder: string | null, query: MemoryCaptureQuery): Promise<void> {
  try {
    const loaded = await backend.memory.captures(query, hostFolder)
    for (const run of loaded) upsertCapture(hostOf(hostFolder), run)
  } catch (error) {
    notify.error('Load memory captures failed', getErrorMessage(error))
  }
}

export async function revertFact(hostFolder: string | null, factId: number): Promise<void> {
  try {
    upsertCapture(hostOf(hostFolder), await backend.memory.revertFact(factId, hostFolder))
  } catch (error) {
    notify.error('Memory change failed', getErrorMessage(error))
  }
}

/** Roles on the host the run belongs to, wherever settings are open. */
export function openRoles(run: CaptureRun): void {
  openSettingsPageFor('roles', runFolder(run))
}
