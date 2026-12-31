import { backend } from '$lib/api/backend'
import { canObserveActiveWork } from '$lib/features/active-work/state.svelte'
import type { ChatController } from '$lib/features/chat/controller.svelte'
import { formatCount } from '$lib/features/chat/format'
import { isActiveJob } from '$lib/features/chat/jobs'
import { releaseChatModels } from '$lib/features/chat/models.svelte'
import * as chats from '$lib/features/chat/registry'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { textModelRevision } from '$lib/features/editor/renderers/monaco/text/modelCache'
import { releaseFolder } from '$lib/features/folders/lifecycle'
import { forgetSidebars } from '$lib/features/folders/sidebar'
import { notify } from '$lib/features/notifications/state.svelte'
import { terminalItemKey, type TerminalDescriptor } from '$lib/features/terminal/identity'
import { terminalAction } from '$lib/features/terminal/lifecycle'
import * as terminals from '$lib/features/terminal/registry'
import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'
import { isPathWithin } from '$lib/utils/paths'
import { snapshotChats } from './chatConsent'
import { clearFolderFocus, getActiveFolderPath, focusFolder } from './focus.svelte'
import type { RightTab, TabId, TextTab } from './model'
import type { OpenChatItem } from '$lib/features/chat/identity'
import {
  getOpenChatForSession,
  getOpenItems,
  getSelectedItem,
  getSelectionRevision,
  removeOpenItems
} from './openItems.svelte'
import { forgetLastChat } from './persistence'
import {
  closeChatTabs,
  closeRightTab,
  closeRightTabs,
  getActiveRightTab,
  getAllRightTabs,
  getRightTab,
  getRightTabs
} from './rightPane.svelte'
import { closeChatViews, newChat, openChat } from './state.svelte'
import { getDirtyTextSurfaceCount, isLastTextReference, isTextSurfaceDirty } from './surfaces/text/buffers.svelte'
import { textTargetName } from './document'

/** Fork the source and put the editable message into the opened destination, without sending it. */
export async function forkAndOpenChat(controller: ChatController, entryId: string): Promise<void> {
  const title = controller.state?.live.title ?? undefined
  const fork = await controller.fork(entryId)
  if (!fork) return
  const itemId = await openChat({
    folderPath: controller.folderPath,
    sessionId: fork.sessionId,
    title
  })
  const destination = itemId && chats.getController(itemId)
  if (destination) destination.draft = fork.editable ?? []
  if (fork.outcome === 'seededExcerpt') {
    notify.info('Forked into a fresh session', 'Started a fresh provider session seeded with prior history.')
  } else if (fork.outcome === 'seededSummarized') {
    notify.info('Forked into a fresh session', 'Started a fresh provider session with a summary of earlier turns.')
  }
}

export async function confirmDiscardDirtyText(action: string, confirmLabel = action): Promise<boolean> {
  const count = getDirtyTextSurfaceCount()
  if (count === 0) return true
  return confirmAsync({
    title: 'Unsaved changes',
    message: `You have ${count} unsaved ${count === 1 ? 'file' : 'files'}. ${action} and lose changes?`,
    confirmLabel,
    cancelLabel: 'Keep editing'
  })
}

type DiscardConsent = Map<object, number>

function canDiscard(tab: RightTab, consent: DiscardConsent, closing?: ReadonlySet<TabId>): boolean {
  if (tab.kind !== 'text' || !isTextSurfaceDirty(tab.id) || !isLastTextReference(tab, closing)) return true
  const current = textModelRevision(tab)
  return current !== null && consent.get(current.model) === current.version
}

async function confirmDiscard(tab: TextTab, consent: DiscardConsent): Promise<boolean> {
  const revision = textModelRevision(tab)
  if (!revision) {
    notify.error(
      'Cannot close editor',
      `${textTargetName(tab.target)} has unsaved changes whose revision could not be verified.`
    )
    return false
  }
  if (
    !(await confirmAsync({
      title: 'Unsaved changes',
      message: `${textTargetName(tab.target)} has unsaved changes. Close and lose them?`,
      confirmLabel: 'Close',
      cancelLabel: 'Keep editing'
    }))
  )
    return false
  consent.set(revision.model, revision.version)
  return true
}

async function closeCheckedTab(tab: RightTab): Promise<boolean> {
  const consent: DiscardConsent = new Map()
  try {
    if (tab.kind === 'terminal') {
      await closeTerminal(tab)
      return getRightTab(tab.id) !== tab
    }
    if (tab.kind === 'browser') {
      return await closeRightTab(tab, () => true)
    }
    while (getRightTab(tab.id) === tab) {
      if (tab.kind === 'text' && !canDiscard(tab, consent) && !(await confirmDiscard(tab, consent))) return false
      if (canDiscard(tab, consent) && (await closeRightTab(tab, () => canDiscard(tab, consent)))) {
        return true
      }
    }
  } catch (error) {
    notify.error('Close tab failed', getErrorMessage(error))
  }
  return false
}

/** End the process; the run stays listed as finished. */
export function stopTerminal(descriptor: TerminalDescriptor): Promise<void> {
  return terminalAction(descriptor, 'stop')
}

/** Discard the host run, then this client's tab for it. A failed close keeps the tab. */
export async function closeTerminal(descriptor: TerminalDescriptor): Promise<void> {
  await terminalAction(descriptor, 'close')
  await forgetTerminalTab(descriptor)
}

/** Remove this client's tab for a run without any host action. */
export async function forgetTerminalTab({ folderPath, runId }: TerminalDescriptor): Promise<void> {
  const key = terminalItemKey(folderPath, runId)
  const tab = getAllRightTabs().find((t) => t.kind === 'terminal' && terminalItemKey(t.folderPath, t.runId) === key)
  if (tab) await closeRightTab(tab, () => true)
  terminals.release(folderPath, runId)
}

export function closeRightTabWithChecks(tabId: TabId): Promise<boolean> {
  const tab = getRightTab(tabId)
  return tab ? closeCheckedTab(tab) : Promise.resolve(false)
}

export function closeActiveRightTab(): Promise<boolean> {
  const tab = getActiveRightTab()
  return tab ? closeCheckedTab(tab) : Promise.resolve(false)
}

/** Close a project's tabs across its folders in this window. Resolves false when a tab stayed open. */
export async function closeProjectGroup(folderPaths: readonly string[]): Promise<boolean> {
  for (const folderPath of folderPaths) {
    for (const tab of [...getRightTabs(folderPath)]) if (!(await closeCheckedTab(tab))) return false
  }
  return true
}

async function runProjectGroupAction(
  folderPaths: readonly string[],
  op: (path: string) => Promise<void>,
  failureTitle: string
): Promise<void> {
  const results = await Promise.allSettled(folderPaths.map(op))
  const failed = results.find((r): r is PromiseRejectedResult => r.status === 'rejected')
  if (failed) notify.error(failureTitle, getErrorMessage(failed.reason))
}

export function pinProjectGroup(folderPaths: readonly string[], pinned: boolean): Promise<void> {
  return runProjectGroupAction(
    folderPaths,
    (path) => backend.projects.setPinned(path, pinned),
    pinned ? 'Pin project failed' : 'Unpin project failed'
  )
}

export function dismissProjectGroup(folderPaths: readonly string[]): Promise<void> {
  return runProjectGroupAction(folderPaths, (path) => backend.projects.dismiss(path), 'Remove from Recent failed')
}

function controllerForSession(folderPath: string, sessionId: string): ChatController | undefined {
  const item = getOpenChatForSession(folderPath, sessionId)
  const controller = item && chats.getController(item.key)
  return controller?.folderPath === folderPath && controller.sessionId === sessionId ? controller : undefined
}

function currentChatState(folderPath: string, sessionId: string) {
  const controller = controllerForSession(folderPath, sessionId)
  return controller?.connection === 'live' &&
    controller.state?.sessionId === sessionId &&
    canObserveActiveWork(folderPath)
    ? controller.state
    : null
}

async function confirmStopChatWork(folderPath: string, sessionId: string): Promise<boolean> {
  const state = currentChatState(folderPath, sessionId)
  // A cached snapshot is for display. Zero cached jobs does not make a close safe.
  let message = 'Stopping this chat may stop background jobs or subagents. Current work could not be verified.'
  if (state && !state.readOnly) {
    let commands = 0
    let children = 0
    for (const job of state.live.jobs) {
      if (!isActiveJob(job.status)) continue
      if (job.kind.kind === 'command' || job.kind.kind === 'script') commands += 1
      else children += 1
    }
    if (commands === 0 && children === 0) return true
    const parts: string[] = []
    if (commands > 0) parts.push(formatCount(commands, 'background job'))
    if (children > 0) parts.push(formatCount(children, 'subagent'))
    message = `Stopping this chat will stop ${parts.join(' and ')}.`
  }
  return confirmAsync({ title: 'Stop Chat', message, confirmLabel: 'Stop Chat', cancelLabel: 'Cancel' })
}

export async function stopChat(folderPath: string, sessionId: string): Promise<boolean> {
  try {
    if (!(await confirmStopChatWork(folderPath, sessionId))) return false
    await backend.chat.close(folderPath, sessionId)
    return true
  } catch (error) {
    notify.error('Stop chat failed', getErrorMessage(error))
    return false
  }
}

function snapshotChatFamily(folderPath: string, sessionId: string) {
  const host = hostOf(folderPath)
  return snapshotChats(
    (item) => hostOf(item.folderPath) === host && (item.sessionId === sessionId || item.rootSessionId === sessionId)
  )
}

export async function markChatDone(folderPath: string, sessionId: string): Promise<boolean> {
  const checked = snapshotChatFamily(folderPath, sessionId)
  if (!(await checked.confirm('Discard and Mark Done'))) return false
  const failure = 'Could not mark chat done'
  try {
    if (!checked.unchanged()) {
      notify.warning(failure, 'The chat changed. Review it before marking it Done.')
      return false
    }
    await backend.chats.done(hostOf(folderPath), sessionId)
    if (!checked.unchanged()) {
      notify.warning(
        'Chat marked Done and kept open locally',
        'The chat changed while being marked Done. Reopen it to continue editing.'
      )
      return true
    }
    closeChatTabs(folderPath, sessionId)
    await closeChatViews(checked.matches)
    return true
  } catch (error) {
    notify.error(failure, getErrorMessage(error))
    return false
  }
}

export async function reopenChat(folderPath: string, sessionId: string): Promise<void> {
  try {
    await backend.chat.resume(folderPath, sessionId)
  } catch (error) {
    notify.error('Reopen chat failed', getErrorMessage(error))
  }
}

/**
 * Moves a chat to `target`: the service stops it if it is working, copies it there and marks
 * the original Done; this window then shows the copy. Resolves false when nothing moved, and
 * throws when the move request fails. A move that succeeded is never retried.
 */
export async function moveChat(source: { folderPath: string; sessionId: string }, target: string): Promise<boolean> {
  const { folderPath, sessionId } = source
  const checked = snapshotChatFamily(folderPath, sessionId)
  if (!(await checked.confirm('Discard and Move'))) return false
  if (!checked.unchanged()) {
    notify.warning('Chat not moved', 'The chat changed. Review it before moving it.')
    return false
  }
  const moved = await backend.chats.moveTo(folderPath, sessionId, target)
  if (moved.sourceOpen !== null) notify.warning('Moved, original not closed', moved.sourceOpen)
  else if (!checked.unchanged()) {
    notify.warning('Moved, original kept open locally', 'The original chat changed while it moved.')
  } else {
    closeChatTabs(folderPath, sessionId)
    await closeChatViews(checked.matches, { fallback: false })
  }
  const errorTitle = "Moved, but couldn't open the chat"
  try {
    await openChat(moved, errorTitle)
  } catch (error) {
    notify.error(errorTitle, getErrorMessage(error))
  }
  if (!getSelectedItem()) await newChat()
  return true
}

/** Gather consent and release blockers before the RPC; only dismiss the checked snapshot on success. */
export async function runWithWorktreeClose<T>(
  roots: readonly string[],
  mutate: (force: boolean) => Promise<T>,
  options?: { removing?: boolean; retry?: (error: unknown) => Promise<boolean | null> }
): Promise<T | null> {
  const within = (path: string) => roots.some((root) => isPathWithin(root, path))
  const overlaps = (path: string) => within(path) || roots.some((root) => isPathWithin(path, root))
  const affectedTab = (tab: RightTab) =>
    within(tab.folderPath) || (tab.kind === 'text' && tab.target.kind === 'disk' && overlaps(tab.target.path))
  const consent: DiscardConsent = new Map()
  const releasedFolders = new Set<string>()
  let releasedFocus: { path: string; selection: number } | undefined
  let succeeded = false

  async function preflight(): Promise<{ tabs: Set<RightTab>; items: Map<string, OpenChatItem> } | null> {
    for (;;) {
      const tabs = getAllRightTabs().filter(affectedTab)
      const closing = new Set(tabs.map((tab) => tab.id))
      const unchecked = tabs.find((tab): tab is TextTab => tab.kind === 'text' && !canDiscard(tab, consent, closing))
      if (unchecked) {
        if (!(await confirmDiscard(unchecked, consent))) return null
        continue // Tabs and edit generations can change while the dialog is open.
      }

      await clearFolderFocus(overlaps, async (path) => {
        releasedFocus = { path, selection: getSelectionRevision() }
        await releaseFolder(path)
        releasedFolders.add(path)
      })

      // Daemon path RPCs can own folders even without an explicit focus claim.
      const items = getOpenItems().filter((item) => within(item.folderPath))
      for (const path of new Set([
        ...roots,
        ...tabs.map((tab) => tab.folderPath).filter(within),
        ...items.map((item) => item.folderPath)
      ])) {
        if (releasedFolders.has(path)) continue
        await releaseFolder(path)
        releasedFolders.add(path)
      }

      const currentTabs = getAllRightTabs().filter(affectedTab)
      const focus = getActiveFolderPath()
      if (focus && overlaps(focus)) continue
      const currentClosing = new Set(currentTabs.map((tab) => tab.id))
      if (currentTabs.some((tab) => !canDiscard(tab, consent, currentClosing))) continue
      return { tabs: new Set(currentTabs), items: new Map(items.map((item) => [item.key, item])) }
    }
  }

  try {
    let force = false
    for (;;) {
      const checked = await preflight()
      if (!checked) return null
      let result: T
      try {
        result = await mutate(force)
      } catch (error) {
        const retry = !force && options?.retry ? await options.retry(error) : null
        if (retry === null) throw error
        if (!retry) return null
        force = true
        continue
      }
      succeeded = true
      forgetSidebars(within)
      if (options?.removing) {
        releaseChatModels(within)
        forgetLastChat((chat) => within(chat.folderPath))
      }
      const closing = new Set([...checked.tabs].filter((tab) => getRightTab(tab.id) === tab).map((tab) => tab.id))
      await closeRightTabs((tab) => checked.tabs.has(tab) && canDiscard(tab, consent, closing))
      // The host drains PTYs and LSP; do not send Stop a second time from the client.
      for (const tab of checked.tabs) {
        if (tab.kind === 'terminal' && getRightTab(tab.id) !== tab) terminals.release(tab.folderPath, tab.runId)
      }
      removeOpenItems((item) => checked.items.get(item.key)?.sessionId === item.sessionId)
      if (getAllRightTabs().some((tab) => affectedTab(tab) && !canDiscard(tab, consent))) {
        notify.warning('Unsaved editors kept open', 'Edits made during the worktree operation were not discarded.')
      }
      return result
    }
  } finally {
    const focus = releasedFocus
    if (focus && (!succeeded || !within(focus.path))) {
      await focusFolder(focus.path, () => {}, {
        when: () => getActiveFolderPath() === null && getSelectionRevision() === focus.selection
      })
    }
  }
}
