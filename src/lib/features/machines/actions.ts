import { openSettingsPage } from '$lib/features/settings/dialog/actions'
import { pairForm } from './pairing.svelte'

export function openMachines(): void {
  openSettingsPage('machines')
}

/** Show the Machines page with a received pairing link filled in. */
export function openPairLink(link: string): void {
  pairForm.input = link
  pairForm.name = null
  openMachines()
}
