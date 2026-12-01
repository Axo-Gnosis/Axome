import { tick } from 'svelte'
import { backend } from '$lib/api/backend'
import type { TabId } from '$lib/features/workbench/model'
import {
  getRightTab,
  moveTextRightTabs,
  openTextTab,
  removeTextRightTabs
} from '$lib/features/workbench/rightPane.svelte'
import { logClientError } from '$lib/utils/client-error'
import { isPathWithin } from '$lib/utils/paths'
import { projectDiskTarget, type DiskTarget, type SnapshotTarget } from '$lib/features/workbench/document'
import { revealTextTab, type TextRevealTarget } from './buffers.svelte'

export type { TextRevealTarget } from './buffers.svelte'

export interface OpenTextOptions {
  temporary?: boolean
  reveal?: TextRevealTarget | null
}

let fileSyncListeners: Promise<void> | null = null

/** Install window-targeted coordinator listeners once for this webview. */
export function ensureTextFileSyncListeners(): Promise<void> {
  if (fileSyncListeners) return fileSyncListeners

  fileSyncListeners = Promise.all([
    backend.files.onPathChanged(({ oldPath, newPath, movedClaims }) => {
      void moveTextRightTabs((path, claimPath) => {
        if (claimPath && movedClaims) return movedClaims[claimPath] ?? null
        return isPathWithin(oldPath, path) ? `${newPath}${path.slice(oldPath.length)}` : null
      }).catch((error) => logClientError('file move update failed', { oldPath, newPath, error }))
    }),
    backend.files.onDeleted(({ filePath, releasedClaims }) => {
      void removeTextRightTabs(filePath, releasedClaims).catch((error) =>
        logClientError('file removal update failed', { filePath, error })
      )
    })
  ])
    .then(() => undefined)
    .catch((error) => {
      fileSyncListeners = null
      throw error
    })
  return fileSyncListeners
}

export async function openTextFile(
  folderPath: string,
  filePath: string,
  options: OpenTextOptions = {}
): Promise<TabId> {
  return openDiskFile(folderPath, projectDiskTarget(folderPath, filePath).path, options)
}

export async function openDiskFile(
  ownerFolder: string,
  absolutePath: string,
  options: OpenTextOptions = {}
): Promise<TabId> {
  await ensureTextFileSyncListeners()
  return openTextFileWithReveal(ownerFolder, { kind: 'disk', path: absolutePath }, options)
}

export async function openTextSnapshot(
  folderPath: string,
  filePath: string,
  gitRef: string,
  refLabel: string,
  options: OpenTextOptions = {}
): Promise<TabId> {
  if (gitRef === 'HEAD') {
    // Pin the tab's identity and persisted revision before HEAD can move.
    // The blob endpoint deliberately accepts only hashes or stash refs.
    const [head] = await backend.git.getBranchCommits(folderPath, 'HEAD', 1)
    if (!head) throw new Error('Could not resolve HEAD')
    gitRef = head.hash
  }
  return openTextFileWithReveal(folderPath, { kind: 'snapshot', filePath, gitRef, refLabel }, options)
}

async function openTextFileWithReveal(
  folderPath: string,
  target: DiskTarget | SnapshotTarget,
  { reveal, ...options }: OpenTextOptions
): Promise<TabId> {
  const tabId = await openTextTab(folderPath, target, options)
  if (reveal) {
    const tab = getRightTab(tabId)
    // Wait for a same-ID replacement's editor to rebind; don't reveal into a later occupant.
    await tick()
    if (tab && getRightTab(tabId) === tab) revealTextTab(tabId, reveal)
  }
  return tabId
}
