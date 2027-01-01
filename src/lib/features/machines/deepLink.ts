import { requireNative } from '$lib/platform'
import { notify } from '$lib/features/notifications/state.svelte'
import { openSharePairLink } from '$lib/features/sharing/actions'
import { openPairLink } from './actions'
import { parsePairLink } from './pairing.svelte'

let resolveReady: () => void
const ready = new Promise<void>((resolve) => {
  resolveReady = resolve
})

export function markDeepLinksReady(): void {
  resolveReady()
}

export function initDeepLinks(): () => void {
  let disposed = false
  let draining = false
  let wake = false
  let unlisten: (() => void) | undefined

  async function drain() {
    wake = true
    if (draining || disposed) return
    draining = true
    try {
      await ready
      while (wake && !disposed) {
        wake = false
        const links = await requireNative().deepLinks.take()
        for (const link of links) {
          const parsed = parsePairLink(link)
          if (!parsed) notify.error('Invalid pairing link', 'Request a fresh link from axome-server pair.')
          else if (parsed.share) openSharePairLink(link)
          else openPairLink(link)
        }
      }
    } catch {
      notify.error('Could not receive links', 'Paste the pairing link into Settings → Machines instead.')
    } finally {
      draining = false
    }
  }

  // Subscribe first, then atomically take the queue: startup and live delivery share one owner.
  const listener = requireNative().deepLinks.onOpen(() => {
    void drain()
  })
  void listener
    .then((cleanup) => {
      if (disposed) cleanup()
      else {
        unlisten = cleanup
        void drain()
      }
    })
    .catch(() => {
      if (!disposed) notify.error('Could not receive links', 'Paste the pairing link into Settings → Machines instead.')
    })
  return () => {
    disposed = true
    unlisten?.()
  }
}
