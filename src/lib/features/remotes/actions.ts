import { openSettingsPage } from '$lib/features/settings/dialog/actions'
import { pairForm } from './state.svelte'

export function openRemoteManager(): void {
  openSettingsPage('remote-servers')
}

/** Show the Remote Servers page with a received pairing link filled in. */
export function openPairLink(link: string): void {
  pairForm.input = link
  pairForm.name = null
  openRemoteManager()
}
