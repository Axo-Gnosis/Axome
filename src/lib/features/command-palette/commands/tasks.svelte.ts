import type { Command, CommandGroup } from './types'
import { getTasksReactive } from '$lib/features/tasks/state.svelte'
import { openTaskRun } from '$lib/features/tasks/service.svelte'
import { getVisibleProjectFolder } from '$lib/features/workbench/openItems.svelte'

export function getTaskPaletteGroups(): CommandGroup[] {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return []

  const tasks = getTasksReactive(folderPath)
  if (tasks.length === 0) return []

  const buckets = new Map<string, Command[]>()
  for (const task of tasks) {
    const heading = task.group?.trim() || 'Tasks'
    const entry: Command = {
      id: `task:${task.id}`,
      label: task.label,
      iconName: task.icon?.trim() || 'terminal',
      keywords: ['task', task.label, task.id, task.group ?? ''],
      onSelect: () => {
        if (getVisibleProjectFolder() === folderPath) void openTaskRun(folderPath, task)
      }
    }
    const existing = buckets.get(heading)
    if (existing) existing.push(entry)
    else buckets.set(heading, [entry])
  }

  return Array.from(buckets, ([heading, commands]) => ({ heading, commands }))
}
