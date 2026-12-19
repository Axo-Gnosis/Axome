import { getHostConnection } from '$lib/api/hostConnection.svelte'
import { getHostTransport } from '$lib/api/transport'
import { getActiveWork, refreshActiveWork } from '$lib/features/active-work/state.svelte'
import { getMachines } from '$lib/features/machines/state.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { openSessionItem } from '$lib/features/workbench/actions.svelte'
import { getOpenItems } from '$lib/features/workbench/openItems.svelte'
import { attachTerminal } from '$lib/features/workbench/state.svelte'
import { backend } from '$lib/api/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'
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
  const server = hostOf(folderPath)
  return (
    (connection === null || connection === 'connected') &&
    (!server || getMachines().find(({ id }) => id === server)?.state === 'connected')
  )
}

/** Chats open in the main view; terminal runs open or reveal their split tab, never launching. */
export function openSessionTarget(target: SessionItem['target']): void {
  if (target.kind === 'chat') void openSessionItem(target)
  else attachTerminal(target).catch((error) => notify.error('Open terminal failed', getErrorMessage(error)))
}

export async function reconnectProjectHost(folderPath: string): Promise<void> {
  const server = hostOf(folderPath)
  if (server) {
    await backend.machines.reconnect(server)
    await refreshActiveWork(folderPath)
  } else {
    getHostTransport().reconnect?.()
  }
}
