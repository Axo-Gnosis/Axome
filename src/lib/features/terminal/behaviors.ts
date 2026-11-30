import { backend } from '$lib/api/backend'
import type { PtyEvent, TerminalIdentity } from '$lib/types/backend'

type RunAddress = { runId: string; folderPath: string }
export type TerminalSessionInit = RunAddress &
  ({ kind: 'shell'; preset: string | null } | { kind: 'task'; taskId: string })

export type TerminalStatus = 'running' | 'exited' | 'failed' | 'unknown'

export type TerminalViewPatch =
  { label: string } | { status: Exclude<TerminalStatus, 'exited'> } | { status: 'exited'; exitCode: number | null }

export type TerminalViewBindings = {
  update(patch: TerminalViewPatch): void
  openLink(target: string): void
  canFocus(): boolean
}

export interface TerminalBehavior {
  identity: TerminalIdentity
  stop(runId: string): Promise<void>
  onTitle: ((title: string) => void) | null
  onEvent(event: PtyEvent): void
  renderErrors: boolean
  canInteract(): boolean
}

export function stopTerminalOnHost(
  folderPath: string,
  runId: string,
  kind: TerminalSessionInit['kind']
): Promise<void> {
  return kind === 'task' ? backend.tasks.stop(folderPath, runId) : backend.shells.stop(folderPath, runId)
}

export function behaviorFor(init: TerminalSessionInit, update: TerminalViewBindings['update']): TerminalBehavior {
  const task = init.kind === 'task'
  let running = false
  return {
    identity: task ? { type: 'task', taskId: init.taskId } : { type: 'shell', preset: init.preset },
    renderErrors: task,
    canInteract: () => !task || running,
    onTitle: task ? null : (title) => update({ label: title }),
    stop: (runId) => stopTerminalOnHost(init.folderPath, runId, init.kind),
    onEvent(event) {
      if (event.type === 'started' || (event.type === 'synced' && !event.exited)) {
        running = true
        update({ status: 'running' })
      } else if (event.type === 'exit') {
        running = false
        update({ status: 'exited', exitCode: event.code ?? null })
      }
    }
  }
}
