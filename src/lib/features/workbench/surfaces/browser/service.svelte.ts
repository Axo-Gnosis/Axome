import { backend } from '$lib/api/backend'
import { platform } from '$lib/platform'
import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import type { TabId } from '$lib/features/workbench/model'
import { getRightTab, openBrowserTab } from '$lib/features/workbench/rightPane.svelte'
import type { HostId } from '$lib/utils/location'
import { normalizeBrowserUrl } from './url'

export {
  fileUrlToDiskLocation,
  formatBrowserDisplayUrl,
  getBrowserTabTitle,
  isFileUrl,
  normalizeBrowserUrl,
  resolveAddressBarInput
} from './url'

export function openNewBrowserTab(
  folderPath: string,
  url?: string | null,
  options?: { reuseUrl?: boolean; title?: string; displayUrl?: string; fileHost?: HostId | null }
): TabId {
  const normalized = normalizeBrowserUrl(url, folderPath)
  return openBrowserTab(folderPath, {
    url: normalized,
    title: options?.title ?? '',
    displayUrl: options?.displayUrl,
    fileHost: options?.fileHost,
    reuseUrl: options?.reuseUrl
  })
}

/**
 * Subscribes to `browser-presented` host events (agent `present: true`) and native
 * `browser-view-new-tab` events (`target="_blank"` links in WebKitGTK).
 */
export function initBrowserEventListeners(): () => void {
  let disposed = false
  let unsubPresented: (() => void) | undefined
  let unsubNewTab: (() => void) | undefined

  void backend.browser
    .onPresented((event) => {
      if (disposed) return
      openNewBrowserTab(event.folderPath, event.url, {
        reuseUrl: true,
        title: event.title,
        displayUrl: event.displayUrl ?? undefined
      })
    })
    .then((unsub) => {
      if (disposed) unsub()
      else unsubPresented = unsub
    })
    .catch(() => {})

  if (platform.native?.browser) {
    void platform.native.browser
      .onNewTab((event) => {
        if (disposed) return
        const sourceTab = getRightTab(event.sourceId)
        const folderPath = sourceTab?.folderPath ?? getActiveFolderPath()
        if (!folderPath) return
        openNewBrowserTab(folderPath, event.url)
      })
      .then((unsub) => {
        if (disposed) unsub()
        else unsubNewTab = unsub
      })
      .catch(() => {})
  }

  return () => {
    disposed = true
    unsubPresented?.()
    unsubNewTab?.()
  }
}
