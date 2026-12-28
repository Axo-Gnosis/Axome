import { confirmAsync, pickAsync } from '$lib/features/confirm/service.svelte'
import { displayLocation } from '$lib/features/machines/state.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { snapshotChats } from './chatConsent'
import { getRecoverableSeed, getRecoverableSeeds } from './openItems.svelte'
import { closeChatViews, recoverSeed } from './state.svelte'

export async function chooseSeedRecovery(): Promise<void> {
  const seeds = getRecoverableSeeds()
  if (!seeds.length) return
  const choice =
    seeds.length === 1
      ? seeds[0].key
      : await pickAsync({
          title: 'Unsent Chats',
          options: seeds.map((item) => ({
            value: item.key,
            label: item.seedLabel,
            description: displayLocation(item.folderPath)
          }))
        })
  const key = seeds.find((item) => item.key === choice)?.key
  const item = key && getRecoverableSeed(key)
  if (!item) return

  const label = `${item.seedLabel}\n${displayLocation(item.folderPath)}`
  const action = await pickAsync({
    title: 'Recover Unsent Chat',
    message: `${label}\n\nOpen to continue this chat. Queued messages send automatically if delivery hasn’t been attempted; after a failed send, retry from the composer.`,
    options: [
      { value: 'open', label: 'Open Chat' },
      { value: 'discard', label: 'Discard Local Input…' }
    ]
  })
  if (action === 'open') {
    await recoverSeed(item.key)
    return
  }
  if (action !== 'discard') return
  if (!getRecoverableSeed(item.key)) return
  const snapshot = snapshotChats((entry) => entry.key === item.key)
  const input = snapshot.descriptions[0] ?? 'local chat view'
  const confirmed = await confirmAsync({
    title: 'Discard Unsent Chat?',
    message: `${label}\n\nDiscard ${input} in this window. This cannot cancel a message already sent.`,
    confirmLabel: 'Discard'
  })
  if (!confirmed) return
  if (!getRecoverableSeed(item.key) || !snapshot.unchanged()) {
    notify.warning('Unsent chat changed', 'Nothing was discarded.')
    return
  }
  await closeChatViews(snapshot.matches)
}
