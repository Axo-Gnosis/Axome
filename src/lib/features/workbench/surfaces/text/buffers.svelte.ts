import { SvelteSet } from 'svelte/reactivity'
import {
  discardTextModelBuffer,
  discardUntitledTextModelBuffer,
  markTextModelBufferSaved
} from '$lib/features/editor/renderers/monaco/text/modelCache'
import type { TabId, TextTab } from '$lib/features/workbench/model'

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

// `$state` does not proxy Set instances; SvelteSet makes add/delete/size/has reactive.
const dirtyTabs = new SvelteSet<TabId>()

// Keep consent across inactive-tab unmounts without retaining streamed bytes.
const largeFileApprovals = new Map<TabId, string>()

export function approveLargeTextFile(tabId: TabId, folderPath: string, filePath: string): void {
  largeFileApprovals.set(tabId, `${folderPath}\0${filePath}`)
}

export function isLargeTextFileApproved(tabId: TabId, folderPath: string, filePath: string): boolean {
  return largeFileApprovals.get(tabId) === `${folderPath}\0${filePath}`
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
export function forgetTab(tab: TextTab, deleted = false): void {
  if (!tab.gitRef) {
    if (tab.filePath === null || deleted || isTextSurfaceDirty(tab.id)) {
      discardTextSurfaceBuffer(tab)
    } else {
      // A clean model can retain its view state, but the next open starts from disk.
      setTextBaseVersion(tab.folderPath, tab.filePath, null)
    }
  }
  largeFileApprovals.delete(tab.id)
  dirtyTabs.delete(tab.id)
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
  if (dirty === dirtyTabs.has(tabId)) return
  if (dirty) dirtyTabs.add(tabId)
  else dirtyTabs.delete(tabId)
}

export function getDirtyTextSurfaceCount(): number {
  return dirtyTabs.size
}

export function isTextSurfaceDirty(tabId: TabId): boolean {
  return dirtyTabs.has(tabId)
}

export function markTextSurfaceSaved(folderPath: string, filePath: string, value: string, version: string): void {
  setTextBaseVersion(folderPath, filePath, version)
  markTextModelBufferSaved(folderPath, filePath, value)
}

/**
 * Disk version behind each buffer's edits, keyed like the model cache so it
 * outlives the surface unmounting. A dirty tab that remounts after an external
 * change must still save against the version its edits were based on —
 * re-reading the file would hand it the current version, and the next save
 * would replace a change the user never saw without a conflict prompt.
 */
const baseVersions = new Map<string, string>()

function baseVersionKey(folderPath: string, filePath: string): string {
  return `${folderPath}:${filePath}`
}

export function setTextBaseVersion(folderPath: string, filePath: string, version: string | null): void {
  const key = baseVersionKey(folderPath, filePath)
  if (version == null) baseVersions.delete(key)
  else baseVersions.set(key, version)
}

export function getTextBaseVersion(folderPath: string, filePath: string): string | null {
  return baseVersions.get(baseVersionKey(folderPath, filePath)) ?? null
}

export function moveTextBaseVersion(folderPath: string, oldPath: string, newPath: string, newFolderPath: string): void {
  const key = baseVersionKey(folderPath, oldPath)
  const version = baseVersions.get(key)
  baseVersions.delete(key)
  if (version != null) baseVersions.set(baseVersionKey(newFolderPath, newPath), version)
}

export function discardTextSurfaceBuffer(tab: Pick<TextTab, 'id' | 'folderPath' | 'filePath' | 'gitRef'>): void {
  if (tab.gitRef) return
  if (tab.filePath == null) {
    discardUntitledTextModelBuffer(tab.folderPath, tab.id)
    return
  }
  setTextBaseVersion(tab.folderPath, tab.filePath, null)
  discardTextModelBuffer(tab.folderPath, tab.filePath)
}

export function getTextTabTitle(tab: TextTab): string {
  return tab.refLabel ? `${tab.fileName} (${tab.refLabel})` : tab.fileName
}
