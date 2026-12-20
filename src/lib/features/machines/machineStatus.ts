import type { ToneStatus } from '$lib/components/ui/status-dot'
import type { MachineState } from '$lib/types/backend'

const STATUS: Record<MachineState, ToneStatus> = {
  connected: { tone: 'success', text: 'Connected' },
  unreachable: { tone: 'danger', text: 'Unreachable' },
  idle: { tone: 'idle', text: 'Idle' }
}

/** How a paired machine's connection state reads everywhere it is shown. */
export function machineStatus(state: MachineState): ToneStatus {
  return STATUS[state]
}
