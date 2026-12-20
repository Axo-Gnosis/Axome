import { createSubscriber } from 'svelte/reactivity'
import { textModelRevision, type TextModelRevision } from '$lib/features/editor/renderers/monaco/text/modelCache'
import { snapshotChats } from './chatConsent'
import { textDocumentKey, textTargetName } from './document'
import { getAllRightTabs } from './rightPane.svelte'
import { getDirtyTextSurfaceCount, isTextSurfaceDirty } from './surfaces/text/buffers.svelte'

/** Keep local to this attempt. A second vote must cover exactly the same work as the first. */
export function snapshotQuitConsent() {
  const chats = snapshotChats()
  const tabs = getAllRightTabs()
  const documents = new Map<string, TextModelRevision | null>()
  const dirty: string[] = []
  for (const tab of tabs) {
    if (tab.kind !== 'text' || !isTextSurfaceDirty(tab.id)) continue
    const key = textDocumentKey(tab.target, tab.id)
    if (documents.has(key)) continue
    documents.set(key, textModelRevision(tab))
    dirty.push(tab.target.kind === 'disk' ? tab.target.path : textTargetName(tab.target))
  }

  // Editing an already-dirty document doesn't change the reactive dirty set.
  const trackEdits = createSubscriber((update) => {
    const listeners = [...documents.values()].flatMap((revision) =>
      revision ? [revision.model.onDidChangeContent(update), revision.model.onWillDispose(update)] : []
    )
    return () => listeners.forEach((listener) => listener.dispose())
  })

  function unchanged(): boolean {
    const current = getAllRightTabs()
    if (current.length !== tabs.length || getDirtyTextSurfaceCount() !== documents.size) return false
    for (const [index, tab] of current.entries()) {
      if (tab !== tabs[index]) return false
      if (tab.kind !== 'text') continue
      const key = textDocumentKey(tab.target, tab.id)
      const expected = documents.get(key)
      if (isTextSurfaceDirty(tab.id) !== (expected !== undefined)) return false
      if (expected === undefined) continue
      const revision = textModelRevision(tab)
      if (!expected || revision?.model !== expected.model || revision.version !== expected.version) return false
    }
    trackEdits()
    return chats.unchanged()
  }

  return { dirty, chats: chats.descriptions, unchanged }
}
