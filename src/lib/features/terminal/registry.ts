import type { RunStatusEvent } from '$lib/types/backend'
import { TerminalManager } from './TerminalManager'
import { behaviorFor, type TerminalSessionInit, type TerminalViewBindings } from './behaviors'
import { terminalItemKey } from './identity'

const terminals = new Map<string, TerminalManager>()

export function updateRunStatus({ runId, state }: RunStatusEvent): void {
  for (const terminal of terminals.values()) {
    if (terminal.id === runId) terminal.updateRunStatus(state === 'reconnecting')
  }
}

export function getOrCreate(init: TerminalSessionInit, view: TerminalViewBindings): TerminalManager {
  const key = terminalItemKey(init.folderPath, init.runId)
  let terminal = terminals.get(key)
  if (!terminal) {
    terminal = new TerminalManager(init.runId, init.folderPath, behaviorFor(init, view.update), view)
    terminals.set(key, terminal)
  }
  return terminal
}

export function get(folderPath: string, runId: string): TerminalManager | undefined {
  return terminals.get(terminalItemKey(folderPath, runId))
}

export function focus(folderPath: string, runId: string): void {
  get(folderPath, runId)?.focus()
}

export function release(folderPath: string, runId: string): void {
  const key = terminalItemKey(folderPath, runId)
  terminals.get(key)?.release()
  terminals.delete(key)
}

export function releaseAll(): void {
  for (const terminal of terminals.values()) terminal.release()
  terminals.clear()
}
