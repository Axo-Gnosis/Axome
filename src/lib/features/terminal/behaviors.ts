import type { StatusTone } from '$lib/components/ui/status-dot'
import type { PtyEvent, TerminalIdentity } from '$lib/types/backend'

type RunAddress = { runId: string; folderPath: string }
export type TerminalSessionInit = RunAddress &
  ({ kind: 'shell'; preset: string | null } | { kind: 'task'; taskId: string })

export type TerminalStatus = 'running' | 'exited' | 'failed' | 'unknown'

export function describeTerminalStatus({ status, exitCode }: { status: TerminalStatus; exitCode: number | null }): {
  tone: StatusTone
  label: string
} {
  switch (status) {
    case 'running':
      return { tone: 'working', label: 'Running' }
    case 'failed':
      return { tone: 'danger', label: 'Failed to start' }
    case 'unknown':
      return { tone: 'waiting', label: 'Status unknown' }
    case 'exited':
      return {
        tone: exitCode !== null && exitCode !== 0 ? 'danger' : 'idle',
        label: exitCode === null ? 'Exited' : `Exited (${exitCode})`
      }
  }
}

export type TerminalViewPatch =
  { label: string } | { status: Exclude<TerminalStatus, 'exited'> } | { status: 'exited'; exitCode: number | null }

export type TerminalViewBindings = {
  update(patch: TerminalViewPatch): void
  openLink(target: string): void
  canFocus(): boolean
}

export interface TerminalBehavior {
  identity: TerminalIdentity
  onTitle: ((title: string) => void) | null
  onEvent(event: PtyEvent): void
  renderErrors: boolean
  canInteract(): boolean
}

export function behaviorFor(init: TerminalSessionInit, update: TerminalViewBindings['update']): TerminalBehavior {
  const task = init.kind === 'task'
  let running = false
  return {
    identity: task ? { type: 'task', taskId: init.taskId } : { type: 'shell', preset: init.preset },
    renderErrors: task,
    canInteract: () => !task || running,
    onTitle: task ? null : (title) => update({ label: title }),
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
