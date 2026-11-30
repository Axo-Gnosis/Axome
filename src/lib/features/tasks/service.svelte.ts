// Task lifecycle orchestration.
//
// The store (state.svelte.ts) is the cache; this module is the
// behavior layer: starting task runs, handling singleton semantics,
// showing the confirm prompt, and opening the terminal main view.

import { backend } from '$lib/api/backend'
import { getActiveTerminals } from '$lib/features/active-work/state.svelte'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { findTask } from '$lib/features/tasks/state.svelte'
import { terminalItemKey } from '$lib/features/terminal/identity'
import { dismissOpenItem, stopTerminalRun } from '$lib/features/workbench/actions.svelte'
import { getOpenItem } from '$lib/features/workbench/openItems.svelte'
import { getActiveTextFilePath } from '$lib/features/workbench/rightPane.svelte'
import { openTerminalView } from '$lib/features/workbench/state.svelte'
import { launchTerminal } from '$lib/features/workbench/surfaces/terminal/manager'
import type { TaskDefinition } from '$lib/types/backend'
import { normalizeAbsolutePath } from '$lib/utils/paths'

// Tracks the most recently launched task per folder so "Re-run Last
// Task" in the palette can fire without re-prompting the user to pick.
const lastTaskByFolder = new Map<string, string>()

function rememberLastTask(folderPath: string, taskId: string): void {
  lastTaskByFolder.set(normalizeAbsolutePath(folderPath), taskId)
}

export function getLastTaskId(folderPath: string): string | null {
  return lastTaskByFolder.get(normalizeAbsolutePath(folderPath)) ?? null
}

async function confirmIfRequired(task: TaskDefinition): Promise<boolean> {
  if (!task.confirm) return true
  return confirmAsync({
    title: 'Run task',
    message: `Run "${task.label}"?`,
    confirmLabel: 'Run',
    cancelLabel: 'Cancel'
  })
}

/**
 * Start a task run and open it in the terminal main view.
 *
 * Behavior:
 * - `confirm: true` → prompt before running. Cancel leaves state unchanged.
 * - `singleton: true` + existing live run → stop the existing run first.
 * - Captures `${file}` from the requested folder before prompting or changing focus.
 */
export async function openTaskRun(
  folderPath: string,
  task: TaskDefinition,
  { activeFilePath = getActiveTextFilePath(folderPath) }: { activeFilePath?: string | null } = {}
): Promise<string | null> {
  if (!(await confirmIfRequired(task))) return null
  return launchTaskRun(folderPath, task, activeFilePath)
}

async function launchTaskRun(
  folderPath: string,
  task: TaskDefinition,
  activeFilePath: string | null,
  replaceRunId?: string
): Promise<string | null> {
  const { id: taskId, label, singleton } = task
  const runId = crypto.randomUUID()
  const replacedKey = replaceRunId === undefined ? null : terminalItemKey(folderPath, replaceRunId)
  const opened = await openTerminalView(
    {
      runId,
      folderPath,
      terminalKind: 'task',
      label,
      taskId
    },
    {
      prepare:
        singleton || replaceRunId !== undefined
          ? async (path) => {
              if (replaceRunId !== undefined) {
                if (replacedKey === null || !getOpenItem(replacedKey)) return false
                if (!(await stopTerminalRun(path, replaceRunId, 'task'))) return false
              }
              if (singleton) {
                const existing = getActiveTerminals().find(
                  (t) =>
                    t.kind.type === 'task' &&
                    t.kind.taskId === taskId &&
                    t.runId !== replaceRunId &&
                    normalizeAbsolutePath(t.folderPath) === path
                )
                if (existing && !(await stopTerminalRun(path, existing.runId, 'task'))) return false
              }
              return replacedKey === null || getOpenItem(replacedKey) !== undefined
            }
          : undefined,
      onOpen: (path) => {
        if (replacedKey !== null) void dismissOpenItem(replacedKey)
        rememberLastTask(path, taskId)
        // Submit inside the claimed action, without waiting for a surface or for stream replay.
        void launchTerminal({ kind: 'task', runId, folderPath: path, taskId }, (params, sinks) =>
          backend.tasks.start({ ...params, taskId, activeFilePath }, sinks)
        ).catch(() => {})
      }
    }
  )
  return opened ? runId : null
}

export async function restartTaskRun(folderPath: string, runId: string, taskId: string): Promise<void> {
  const task = findTask(folderPath, taskId)
  if (!task) {
    notify.error('Cannot restart task', `Task "${taskId}" is no longer defined in .axome/tasks.jsonc`)
    return
  }
  const activeFilePath = getActiveTextFilePath(folderPath)
  if (!(await confirmIfRequired(task))) return
  await launchTaskRun(folderPath, task, activeFilePath, runId)
}

/**
 * Launch the most recently run task in this folder. Returns null
 * when no prior task has been launched or the stored task id is no
 * longer present in `.axome/tasks.jsonc`.
 */
export async function rerunLastTask(folderPath: string): Promise<string | null> {
  const taskId = getLastTaskId(folderPath)
  if (!taskId) return null
  const task = findTask(folderPath, taskId)
  return task ? openTaskRun(folderPath, task) : null
}
