import type { StatusTone } from '$lib/components/ui/status-dot'
import type { MachineState } from '$lib/types/backend'

export function machineTone(state: MachineState): StatusTone {
  switch (state) {
    case 'connected':
      return 'success'
    case 'unreachable':
      return 'danger'
    case 'connecting':
      return 'waiting'
    default:
      return 'idle'
  }
}
