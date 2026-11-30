import { splitRemotePath } from '$lib/utils/paths'

/** Run IDs belong to the host that issued them, not the aggregating desktop. */
export function terminalItemKey(folderPath: string, runId: string): string {
  return `term:${JSON.stringify([splitRemotePath(folderPath)?.server ?? null, runId])}`
}
