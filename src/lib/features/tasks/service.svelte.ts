import { backend } from '$lib/api/backend'
import { getActiveTerminals } from '$lib/features/active-work/state.svelte'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { findTask } from '$lib/features/tasks/state.svelte'
import { closeTerminal } from '$lib/features/workbench/actions.svelte'
import type { TerminalTab } from '$lib/features/workbench/model'
import { getActiveTextFilePath } from '$lib/features/workbench/rightPane.svelte'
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
 * Start a task run and open its terminal in the project split.
 *
 * Behavior:
 * - `confirm: true` → prompt before running. Cancel leaves state unchanged.
 * - `singleton: true` + existing live run → close the existing run first.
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
  replace?: TerminalTab
): Promise<string | null> {
  const { id: taskId, label, singleton } = task
  const runId = await launchTerminal(
    { folderPath, terminalKind: 'task', label, preset: null, taskId },
    (params, sinks) => backend.tasks.start({ ...params, taskId, activeFilePath }, sinks),
    {
      replace,
      prepare: singleton
        ? async (path) => {
            const existing = getActiveTerminals().find(
              (row) =>
                row.kind.type === 'task' &&
                row.kind.taskId === taskId &&
                row.runId !== replace?.runId &&
                normalizeAbsolutePath(row.folderPath) === path
            )
            if (existing) {
              await closeTerminal({ ...existing, kind: 'terminal', terminalKind: 'task', label, preset: null, taskId })
            }
            return true
          }
        : undefined
    }
  )
  if (runId) rememberLastTask(folderPath, taskId)
  return runId
}

export async function restartTaskRun(tab: TerminalTab): Promise<void> {
  const { folderPath, taskId } = tab
  const task = taskId ? findTask(folderPath, taskId) : undefined
  if (!task) {
    notify.error('Cannot restart task', `Task "${taskId}" is no longer defined in .axome/tasks.jsonc`)
    return
  }
  const activeFilePath = getActiveTextFilePath(folderPath)
  if (!(await confirmIfRequired(task))) return
  await launchTaskRun(folderPath, task, activeFilePath, tab)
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
