import { normalizeAbsolutePath } from '$lib/utils/paths'
import { stopTerminalOnHost, type TerminalSessionInit } from './behaviors'
import * as terminals from './registry'

export async function stopTerminalProcess(
  folderPath: string,
  runId: string,
  kind: TerminalSessionInit['kind']
): Promise<boolean> {
  const manager = terminals.get(folderPath, runId)
  if (
    manager &&
    manager.behavior.identity.type === kind &&
    normalizeAbsolutePath(manager.folderPath) === normalizeAbsolutePath(folderPath)
  ) {
    return manager.stopPty()
  }
  await stopTerminalOnHost(folderPath, runId, kind)
  return true
}
