import type { ChatItemId, OpenChatItem } from '$lib/features/chat/identity'
import { snapshotWork, workUnchanged, type ChatWorkSnapshot } from '$lib/features/chat/registry'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { getOpenItems } from './openItems.svelte'

/** Window-local only. Recheck after every await, including the confirmation itself. */
export function snapshotChats(matches: (item: OpenChatItem) => boolean = () => true) {
  const items = new Map<ChatItemId, { item: OpenChatItem; work: ChatWorkSnapshot }>()
  const descriptions: string[] = []
  for (const item of getOpenItems().filter(matches)) {
    const work = snapshotWork(item.key)
    items.set(item.key, { item, work })
    if (work.kinds.length) descriptions.push(`${item.title}: ${work.kinds.join(', ')}`)
  }

  function unchanged(): boolean {
    const current = getOpenItems().filter(matches)
    if (current.length !== items.size) return false
    return current.every(({ key, folderPath, sessionId, rootSessionId }) => {
      // Discovery can replace the item to refresh its title or icon without changing the view.
      const before = items.get(key)
      return (
        before?.item.folderPath === folderPath &&
        before.item.sessionId === sessionId &&
        before.item.rootSessionId === rootSessionId &&
        workUnchanged(key, before.work)
      )
    })
  }

  async function confirm(confirmLabel: string): Promise<boolean> {
    if (!descriptions.length) return true
    return confirmAsync({
      title: 'Discard unsent chat work?',
      message: `This will discard the following input in this window:\n\n${descriptions.join('\n')}`,
      confirmLabel,
      cancelLabel: 'Cancel'
    })
  }

  return { matches, descriptions, unchanged, confirm }
}
