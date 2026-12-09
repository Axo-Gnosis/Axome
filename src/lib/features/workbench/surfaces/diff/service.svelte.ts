import { backend } from '$lib/api/backend'
import { notify } from '$lib/features/notifications/state.svelte'
import type { ChatDiffFile, CompareFileSide, CompareSide, DiffTab, TabId } from '$lib/features/workbench/model'
import { openDiffTab } from '$lib/features/workbench/rightPane.svelte'
import { openTextSnapshot } from '$lib/features/workbench/surfaces/text/service.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import { basename } from '$lib/utils/paths'

interface OpenDiffOptions {
  temporary?: boolean
}

export async function openWorkingTreeDiff(
  folderPath: string,
  staged: boolean,
  scopePath: string | null = null,
  initialFile: string | null = null,
  options: OpenDiffOptions = {}
): Promise<TabId> {
  return openDiffTab(folderPath, { kind: 'working', staged, scopePath }, initialFile, options.temporary)
}

export async function openCommitDiff(
  folderPath: string,
  commitHash: string,
  shortHash: string,
  message: string,
  initialFile: string | null = null,
  options: OpenDiffOptions = {}
): Promise<TabId> {
  return openDiffTab(folderPath, { kind: 'commit', commitHash, shortHash, message }, initialFile, options.temporary)
}

export async function openStashDiff(
  folderPath: string,
  stashIndex: number,
  message: string,
  initialFile: string | null = null,
  options: OpenDiffOptions = {}
): Promise<TabId> {
  return openDiffTab(folderPath, { kind: 'stash', stashIndex, message }, initialFile, options.temporary)
}

export async function openRangeDiff(
  folderPath: string,
  base: { rev: string; label: string },
  target: { rev: string; label: string } | null,
  options: OpenDiffOptions = {}
): Promise<TabId | null> {
  try {
    const hashes = await Promise.all(
      [base.rev, ...(target ? [target.rev] : [])].map(async (rev) => {
        if (/^[0-9a-f]{40}$/i.test(rev)) return rev
        const hash = (await backend.git.getBranchCommits(folderPath, rev, 1))[0]?.hash
        if (!hash) throw new Error(`Could not resolve ${rev}`)
        return hash
      })
    )
    return openDiffTab(
      folderPath,
      {
        kind: 'range',
        base: hashes[0],
        baseLabel: base.label,
        target: target ? hashes[1] : null,
        targetLabel: target?.label ?? 'Working Tree'
      },
      null,
      options.temporary
    )
  } catch (error) {
    notify.error('Compare failed', getErrorMessage(error))
    return null
  }
}

export function openCompareDiff(folderPath: string, left: CompareSide, right: CompareFileSide): TabId {
  return openDiffTab(folderPath, { kind: 'compare', left, right })
}

/** What a chat changed: one turn's files, or the whole chat's with scope `session`. */
export function openChatDiff(
  folderPath: string,
  sessionId: string,
  scope: string,
  label: string,
  files: ChatDiffFile[],
  initialFile: string | null = null,
  options: OpenDiffOptions = {}
): TabId {
  return openDiffTab(folderPath, { kind: 'chat', sessionId, scope, label, files }, initialFile, options.temporary)
}

export function compareSideLabel(side: CompareSide): string {
  return side.kind === 'clipboard' ? 'Clipboard' : basename(side.path)
}

export function openCommitSnapshot(folderPath: string, filePath: string, commitHash: string): Promise<TabId> {
  const short = commitHash.slice(0, 7)
  return openTextSnapshot(folderPath, filePath, commitHash, short)
}

export function openStashSnapshot(folderPath: string, filePath: string, stashIndex: number): Promise<TabId> {
  const stashRef = `stash@{${stashIndex}}`
  return openTextSnapshot(folderPath, filePath, stashRef, `stash-${stashIndex}`)
}

export function openHeadSnapshot(folderPath: string, filePath: string): Promise<TabId> {
  return openTextSnapshot(folderPath, filePath, 'HEAD', 'HEAD')
}

export function getDiffTabTitle(tab: DiffTab): string {
  switch (tab.source.kind) {
    case 'working':
      return tab.source.scopePath
        ? `Changes: ${tab.source.scopePath}`
        : tab.source.staged
          ? 'Staged Changes'
          : 'Changes'
    case 'commit':
      return tab.source.shortHash
    case 'stash':
      return `stash@{${tab.source.stashIndex}}`
    case 'range':
      return `${tab.source.baseLabel} ↔ ${tab.source.targetLabel}`
    case 'compare':
      return `${compareSideLabel(tab.source.left)} ↔ ${compareSideLabel(tab.source.right)}`
    case 'chat':
      return tab.source.label || 'Changes'
    default: {
      const _exhaustive: never = tab.source
      return _exhaustive
    }
  }
}
