import type { TerminalIdentity } from '$lib/types/backend'
import { splitRemotePath } from '$lib/utils/paths'

/** Placement of one host run. A run ID names one process, ever. */
export interface TerminalDescriptor {
  kind: 'terminal'
  folderPath: string
  runId: string
  terminalKind: 'shell' | 'task'
  label: string
  preset: string | null
  taskId: string | null
}

export function terminalIdentity({ terminalKind, preset, taskId }: TerminalDescriptor): TerminalIdentity {
  return terminalKind === 'task' ? { type: 'task', taskId: taskId ?? '' } : { type: 'shell', preset }
}

/** Run IDs belong to the host that issued them, not the aggregating desktop. */
export function terminalItemKey(folderPath: string, runId: string): string {
  return `term:${JSON.stringify([splitRemotePath(folderPath)?.server ?? null, runId])}`
}
