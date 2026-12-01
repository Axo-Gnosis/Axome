import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import {
  discardTextModelBuffer,
  markTextModelBufferSaved,
  renameTextModelBuffer
} from '$lib/features/editor/renderers/monaco/text/modelCache'
import type { TabId, TextTab } from '$lib/features/workbench/model'
import { textDocumentKey, textTargetName } from '$lib/features/workbench/document'

export type TextRevealTarget =
  | {
      kind: 'range'
      startLineNumber: number
      startColumn: number
      endLineNumber: number
      endColumn: number
    }
  | {
      kind: 'position'
      lineNumber: number
      column: number
    }

export interface MountedTextSurfaceController {
  focus: () => void
  reveal: (target: TextRevealTarget) => void
}

const pendingReveals = new Map<TabId, TextRevealTarget>()
const mountedControllers = new Map<TabId, MountedTextSurfaceController>()

// Retained tab references outlive mounted editors. A document can appear in several panes.
const documentsByTab = new SvelteMap<TabId, string>()
const dirtyDocuments = new SvelteSet<string>()
const diskBases = new SvelteMap<string, { value: string; version: string }>()

export function retainTextTab(tab: TextTab): void {
  if (tab.target.kind !== 'snapshot') documentsByTab.set(tab.id, textDocumentKey(tab.target, tab.id))
}

export function isLastTextReference(tab: TextTab, closing?: ReadonlySet<string>): boolean {
  const key = documentsByTab.get(tab.id)
  return !key || ![...documentsByTab].some(([id, path]) => path === key && id !== tab.id && !closing?.has(id))
}

// Keep consent across inactive-tab unmounts without retaining streamed bytes.
const largeFileApprovals = new Map<TabId, string>()

export function approveLargeTextFile(tabId: TabId, path: string): void {
  largeFileApprovals.set(tabId, path)
}

export function isLargeTextFileApproved(tabId: TabId, path: string): boolean {
  return largeFileApprovals.get(tabId) === path
}

export function revealTextTab(tabId: TabId, target: TextRevealTarget): void {
  const controller = mountedControllers.get(tabId)
  if (controller) {
    controller.reveal(target)
    controller.focus()
    return
  }
  pendingReveals.set(tabId, target)
}

/** Forget the outgoing tab, not the replacement that may adopt its ID. */
export function forgetTab(tab: TextTab): void {
  const key = documentsByTab.get(tab.id)
  if (key && isLastTextReference(tab)) {
    discardTextModelBuffer(tab.target.kind === 'disk' ? tab.target.path : null, tab.id)
    diskBases.delete(key)
    dirtyDocuments.delete(key)
  }
  documentsByTab.delete(tab.id)
  largeFileApprovals.delete(tab.id)
  pendingReveals.delete(tab.id)
  mountedControllers.delete(tab.id)
}

export function registerMountedTextSurface(tabId: TabId, controller: MountedTextSurfaceController): void {
  mountedControllers.set(tabId, controller)
}

export function unregisterMountedTextSurface(tabId: TabId, controller?: MountedTextSurfaceController): void {
  if (controller && mountedControllers.get(tabId) !== controller) return
  mountedControllers.delete(tabId)
}

export function takePendingTextReveal(tabId: TabId): TextRevealTarget | null {
  const target = pendingReveals.get(tabId) ?? null
  if (target) pendingReveals.delete(tabId)
  return target
}

export function setTextSurfaceDirty(tabId: TabId, dirty: boolean): void {
  const key = documentsByTab.get(tabId)
  if (!key) return
  if (dirty) dirtyDocuments.add(key)
  else dirtyDocuments.delete(key)
}

export function getDirtyTextSurfaceCount(): number {
  return dirtyDocuments.size
}

export function isTextSurfaceDirty(tabId: TabId): boolean {
  const key = documentsByTab.get(tabId)
  return key !== undefined && dirtyDocuments.has(key)
}

/** Optimistic saves use the version behind the shared edits, not a fresh disk read. */
export function getTextDiskBase(path: string): { value: string; version: string } | undefined {
  return diskBases.get(path)
}

export function markTextSurfaceSaved(path: string, value: string, version: string, reload = false): void {
  diskBases.set(path, { value, version })
  if (markTextModelBufferSaved(path, value, reload)) dirtyDocuments.add(path)
  else dirtyDocuments.delete(path)
}

export function moveTextBuffer(from: TextTab, to: TextTab): void {
  if (from.target.kind !== 'disk' || to.target.kind !== 'disk') return
  const oldPath = from.target.path
  const newPath = to.target.path
  renameTextModelBuffer(oldPath, newPath)
  const base = diskBases.get(oldPath)
  if (base) diskBases.set(newPath, base)
  if (dirtyDocuments.has(oldPath)) dirtyDocuments.add(newPath)
  if (isLastTextReference(from)) {
    diskBases.delete(oldPath)
    dirtyDocuments.delete(oldPath)
  }
  documentsByTab.set(to.id, newPath)
  if (largeFileApprovals.get(from.id) === oldPath) largeFileApprovals.set(to.id, newPath)
}

export function getTextTabTitle(tab: TextTab): string {
  const label = textTargetName(tab.target)
  return tab.target.kind === 'snapshot' && tab.target.refLabel ? `${label} (${tab.target.refLabel})` : label
}
