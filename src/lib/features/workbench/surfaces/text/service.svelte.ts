import { tick } from 'svelte'
import { backend } from '$lib/api/backend'
import { renameTextModelBuffer } from '$lib/features/editor/renderers/monaco/text/modelCache'
import type { TabId } from '$lib/features/workbench/model'
import {
  getRightTab,
  moveTextRightTabs,
  openTextTab,
  removeTextRightTabs
} from '$lib/features/workbench/rightPane.svelte'
import { logClientError } from '$lib/utils/client-error'
import { isPathWithin, normalizeAbsolutePath, resolveProjectFile, toProjectRelativePath } from '$lib/utils/paths'
import { moveTextBaseVersion, revealTextTab, type TextRevealTarget } from './buffers.svelte'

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
    backend.files.onPathChanged(({ oldPath, newPath, folderPath, movedClaims }) => {
      void moveTextRightTabs(
        (tab) => {
          const logicalPath = resolveProjectFile(tab.folderPath, tab.filePath)
          const nextPath =
            tab.claimPath && movedClaims
              ? movedClaims[tab.claimPath]
              : isPathWithin(oldPath, logicalPath)
                ? `${newPath}${logicalPath.slice(oldPath.length)}`
                : undefined
          if (!nextPath) return null

          const relative = toProjectRelativePath(tab.folderPath, nextPath)
          if (relative !== null) return { folderPath: tab.folderPath, filePath: relative }
          const nextFolder = normalizeAbsolutePath(folderPath)
          const nextRelative = toProjectRelativePath(nextFolder, nextPath)
          return nextRelative === null ? null : { folderPath: nextFolder, filePath: nextRelative }
        },
        (tab, destination) => {
          renameTextModelBuffer(tab.folderPath, tab.filePath, destination.filePath, destination.folderPath)
          moveTextBaseVersion(tab.folderPath, tab.filePath, destination.filePath, destination.folderPath)
        }
      ).catch((error) => logClientError('file move update failed', { oldPath, newPath, error }))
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
  await ensureTextFileSyncListeners()
  return openTextFileWithReveal(folderPath, filePath, options)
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
  return openTextFileWithReveal(folderPath, filePath, { ...options, gitRef, refLabel })
}

async function openTextFileWithReveal(
  folderPath: string,
  filePath: string,
  { reveal, ...options }: OpenTextOptions & { gitRef?: string; refLabel?: string }
): Promise<TabId> {
  const tabId = await openTextTab(folderPath, filePath, options)
  if (reveal) {
    const tab = getRightTab(tabId)
    // Wait for a same-ID replacement's editor to rebind; don't reveal into a later occupant.
    await tick()
    if (tab && getRightTab(tabId) === tab) revealTextTab(tabId, reveal)
  }
  return tabId
}
