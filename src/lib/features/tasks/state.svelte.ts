// Reactive store of parsed task definitions per folder.
//
// Fetches lazily on first access and refreshes when the backend emits
// a `tasks-changed` event (triggered by the notify watcher on
// `.axome/tasks.jsonc`). Never throws on load failure — returns an
// empty list so the palette and menus stay responsive when the file
// is missing or malformed.

import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { notify } from '$lib/features/notifications/state.svelte'
import type { TaskDefinition } from '$lib/types/backend'

const tasksByFolder = new SvelteMap<string, TaskDefinition[]>()
const reads = new Map<string, symbol>()

let listenerBooted = false

async function ensureListener(): Promise<void> {
  if (listenerBooted) return
  listenerBooted = true
  try {
    // Payload is the canonical folder path whose tasks file changed.
    await backend.tasks.onChanged((folderPath) => {
      if (tasksByFolder.has(folderPath) || reads.has(folderPath)) void refreshTasks(folderPath)
    })
  } catch (err) {
    listenerBooted = false
    console.warn('Failed to subscribe to tasks-changed:', err)
  }
}

export async function refreshTasks(folderPath: string, current: () => boolean = () => true): Promise<TaskDefinition[]> {
  void ensureListener()
  const ticket = Symbol()
  reads.set(folderPath, ticket)
  const active = () => reads.get(folderPath) === ticket && current()
  try {
    const list = await backend.tasks.list(folderPath)
    if (active()) tasksByFolder.set(folderPath, list)
    return list
  } catch (err) {
    if (active()) notify.error('Could not load tasks', String(err))
    return []
  } finally {
    if (reads.get(folderPath) === ticket) reads.delete(folderPath)
  }
}

/**
 * Only a committed result counts as loaded. A superseded or abandoned
 * initial read must not prevent a later visit from trying again.
 */
export function getTasksReactive(folderPath: string): TaskDefinition[] {
  const tasks = tasksByFolder.get(folderPath)
  if (!tasks && !reads.has(folderPath)) void refreshTasks(folderPath)
  return tasks ?? []
}

export function findTask(folderPath: string, taskId: string): TaskDefinition | null {
  return tasksByFolder.get(folderPath)?.find((t) => t.id === taskId) ?? null
}
