import { openDraftAt } from '$lib/features/workbench/actions.svelte'
import { closeBrowser, getBrowserRequest } from './state.svelte'

/** Open the chosen folder without dismissing a browser request that replaced this one. */
export async function goToFolder(path: string): Promise<void> {
  const opening = getBrowserRequest()
  const opened = await openDraftAt(path)
  if (opened && opening === getBrowserRequest()) closeBrowser()
}
