// The web page's control connection to its server; null on desktop.

import type { HostConnectionState } from '$lib/api/client'

let state = $state<HostConnectionState | null>(null)

export function getHostConnection(): HostConnectionState | null {
  return state
}

export function setHostConnection(next: HostConnectionState): void {
  state = next
}
