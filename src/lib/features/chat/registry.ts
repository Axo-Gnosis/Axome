import type { TabId } from '$lib/features/workbench/model'
import { ChatController } from './controller.svelte'
import { ChatTabView } from './tabView.svelte'

const tabs = new Map<TabId, { controller: ChatController; view: ChatTabView }>()

export function getOrCreateTab(tabId: TabId) {
  let tab = tabs.get(tabId)
  if (!tab) {
    tab = { controller: new ChatController({ kind: 'tab', tabId }), view: new ChatTabView() }
    tabs.set(tabId, tab)
  }
  return tab
}

export function getOrCreate(tabId: TabId): ChatController {
  return getOrCreateTab(tabId).controller
}

export function get(tabId: TabId): ChatController | undefined {
  return tabs.get(tabId)?.controller
}

export function dispose(tabId: TabId): void {
  release(tabId)
}

export function release(tabId: TabId): void {
  get(tabId)?.release()
  tabs.delete(tabId)
}

export function releaseAll(): void {
  for (const { controller } of tabs.values()) controller.release()
  tabs.clear()
}
