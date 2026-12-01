import { getHostConnection } from '$lib/api/hostConnection.svelte'
import { getHostTransport } from '$lib/api/transport'
import { getActiveWork, refreshActiveWork } from '$lib/features/active-work/state.svelte'
import { getRemoteStatus } from '$lib/features/remotes/status.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { openSessionItem } from '$lib/features/workbench/actions.svelte'
import { getOpenItems } from '$lib/features/workbench/openItems.svelte'
import { attachTerminal } from '$lib/features/workbench/state.svelte'
import { platform } from '$lib/platform'
import { getErrorMessage } from '$lib/utils/client-error'
import { serverOf } from '$lib/utils/paths'
import { indexSessionWork, type SessionItem } from './items'

const workByFolder = $derived.by(() => {
  const { chats, terminals } = getActiveWork()
  return indexSessionWork({ activeChats: chats, activeTerminals: terminals, openItems: getOpenItems() })
})

export function getSessionWorkByFolder() {
  return workByFolder
}

export function isProjectHostConnected(folderPath: string): boolean {
  const connection = getHostConnection()
  const server = serverOf(folderPath)
  return (
    (connection === null || connection === 'connected') && (!server || getRemoteStatus(server)?.connected !== false)
  )
}

/** Chats open in the main view; terminal runs open or reveal their split tab, never launching. */
export function openSessionTarget(target: SessionItem['target']): void {
  if (target.kind === 'chat') void openSessionItem(target)
  else attachTerminal(target).catch((error) => notify.error('Open terminal failed', getErrorMessage(error)))
}

export async function reconnectProjectHost(folderPath: string): Promise<void> {
  const server = serverOf(folderPath)
  if (server && platform.native) {
    await platform.native.remotes.reconnect(server)
    await refreshActiveWork(folderPath)
  } else {
    getHostTransport().reconnect?.()
  }
}
