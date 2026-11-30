import { getActiveWork } from '$lib/features/active-work/state.svelte'
import { getOpenItems } from '$lib/features/workbench/openItems.svelte'
import { indexSessionWork } from './items'

const workByFolder = $derived.by(() => {
  const { chats, terminals } = getActiveWork()
  return indexSessionWork({ activeChats: chats, activeTerminals: terminals, openItems: getOpenItems() })
})

export function getSessionWorkByFolder() {
  return workByFolder
}
