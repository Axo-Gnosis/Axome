import { backend } from '$lib/api/backend'
import { terminalIdentity, type TerminalDescriptor } from './identity'
import * as terminals from './registry'

/** Stop keeps the finished run listed; close discards it. Both wait for a submitted start, never its replay. */
export async function terminalAction(descriptor: TerminalDescriptor, action: 'stop' | 'close'): Promise<void> {
  const { folderPath, runId } = descriptor
  await terminals.get(folderPath, runId)?.awaitStart()
  await backend.pty[action](folderPath, runId, terminalIdentity(descriptor))
}
