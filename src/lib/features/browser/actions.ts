import { openFolder } from '$lib/features/workbench/state.svelte'
import { closeBrowser, getBrowserRequest } from './state.svelte'

/** Open the chosen folder without dismissing a browser request that replaced this one. */
export async function goToFolder(path: string): Promise<void> {
  const opening = getBrowserRequest()
  const opened = (await openFolder(path)) !== null
  if (opened && opening === getBrowserRequest()) closeBrowser()
}
