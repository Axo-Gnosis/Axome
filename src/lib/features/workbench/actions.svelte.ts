import { backend } from '$lib/api/backend'
import { canObserveActiveWork, getActiveChat } from '$lib/features/active-work/state.svelte'
import type { ChatController } from '$lib/features/chat/controller.svelte'
import { formatCount } from '$lib/features/chat/format'
import type { ChatItemId } from '$lib/features/chat/identity'
import { isActiveJob } from '$lib/features/chat/jobs'
import { releaseChatModels } from '$lib/features/chat/models.svelte'
import * as chats from '$lib/features/chat/registry'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { textModelRevision } from '$lib/features/editor/renderers/monaco/text/modelCache'
import { releaseFolder } from '$lib/features/folders/lifecycle'
import { forgetSidebars } from '$lib/features/folders/sidebar'
import { notify } from '$lib/features/notifications/state.svelte'
import type { ChatSessionTarget } from '$lib/features/sessions/openItem'
import { invalidateSessionIndexes, setSessionArchived, setSessionPinned } from '$lib/features/sessions/state.svelte'
import { terminalItemKey, type TerminalDescriptor } from '$lib/features/terminal/identity'
import { terminalAction } from '$lib/features/terminal/lifecycle'
import * as terminals from '$lib/features/terminal/registry'
import { platform } from '$lib/platform'
import { getErrorMessage } from '$lib/utils/client-error'
import { isPathWithin, normalizeAbsolutePath, splitRemotePath } from '$lib/utils/paths'
import { clearActiveProject, getActiveFolderPath, setActiveProject } from './focus.svelte'
import type { OpenItem, RightTab, TabId, TextTab } from './model'
import {
  getOpenChatForSession,
  getOpenItem,
  getOpenItems,
  getSelectionRevision,
  removeOpenItems
} from './openItems.svelte'
import {
  closeRightTab,
  closeRightTabs,
  getActiveRightTab,
  getAllRightTabs,
  getRightTab,
  releaseRightTabClaim,
  restoreRightTabClaim
} from './rightPane.svelte'
import { activateOpenItem, selectChatView } from './state.svelte'
import { getDirtyTextSurfaceCount, isLastTextReference, isTextSurfaceDirty } from './surfaces/text/buffers.svelte'
import { textTargetName } from './document'

/** Open by client ID when retained; otherwise open the host destination. Returns null on failed focus. */
export async function openSessionItem(item: ChatSessionTarget): Promise<ChatItemId | null> {
  if (item.key !== undefined) return (await activateOpenItem(item.key)) ? item.key : null
  return setActiveProject(item.folderPath, (path) => selectChatView(path, item.sessionId, item))
}

/** Reuse a draft unless a seed is supplied for the first message of a new chat. */
export function newChat(folderPath: string, seed?: chats.ChatSeed): Promise<ChatItemId | null> {
  return setActiveProject(folderPath, (path) => selectChatView(path, null, { seed }))
}

/** Fork the source and put the editable message into the opened destination, without sending it. */
export async function forkAndOpenChat(controller: ChatController, entryId: string): Promise<void> {
  const title = controller.state?.live.title ?? undefined
  const fork = await controller.fork(entryId)
  if (!fork) return
  const itemId = await openSessionItem({
    kind: 'chat',
    folderPath: controller.folderPath,
    sessionId: fork.sessionId,
    title
  })
  const destination = itemId && chats.getController(itemId)
  if (destination) destination.draft = fork.editable ?? []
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
    while (getRightTab(tab.id) === tab) {
      if (tab.kind === 'text' && !canDiscard(tab, consent) && !(await confirmDiscard(tab, consent))) return false
      if (canDiscard(tab, consent) && (await closeRightTab(tab, () => canDiscard(tab, consent)))) return true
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
  let message = 'Closing this chat may stop background jobs or subagents. Current work could not be verified.'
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
    message = `Closing this chat will stop ${parts.join(' and ')}.`
  }
  return confirmAsync({ title: 'Close Chat', message, confirmLabel: 'Stop and Close', cancelLabel: 'Cancel' })
}

function dismissItems(matches: (item: OpenItem) => boolean) {
  const result = removeOpenItems(matches)
  for (const item of result.removed) chats.releaseEntry(item.key)
  return result
}

/** Dismiss a local view without sending any stop/close to the host. */
export async function dismissOpenItem(key: string): Promise<void> {
  const { selectedRemoved, neighborKey } = dismissItems((item) => item.key === key)
  if (!selectedRemoved) return
  const revision = getSelectionRevision()
  const stillClosing = () => getSelectionRevision() === revision
  if (neighborKey && (await activateOpenItem(neighborKey, stillClosing))) return
  await clearActiveProject(stillClosing)
}

/** Explicitly close a live chat in a normalized folder and release its controller. */
export async function closeChatSession(folderPath: string, sessionId: string): Promise<boolean> {
  try {
    if (!(await confirmStopChatWork(folderPath, sessionId))) return false
    const controller = controllerForSession(folderPath, sessionId)
    if (controller) await controller.close()
    else await backend.chat.close(folderPath, sessionId)
    const item = getOpenChatForSession(folderPath, sessionId)
    if (item) await dismissOpenItem(item.key)
    return true
  } catch (error) {
    notify.error('Close chat failed', getErrorMessage(error))
    return false
  }
}

async function closeChatIfLive(folderPath: string, sessionId: string): Promise<boolean> {
  const state = currentChatState(folderPath, sessionId)
  if ((state && !state.readOnly) || getActiveChat(folderPath, sessionId) || !canObserveActiveWork(folderPath)) {
    return closeChatSession(folderPath, sessionId)
  }
  return true
}

/** Archive or unarchive an indexed session; a live chat must first pass checked close. */
export async function archiveSession(folderPath: string, sessionId: string, archived: boolean): Promise<void> {
  try {
    const folder = normalizeAbsolutePath(folderPath)
    if (archived && !(await closeChatIfLive(folder, sessionId))) return
    await setSessionArchived(folder, sessionId, archived)
    const retained = archived ? getOpenChatForSession(folder, sessionId) : undefined
    if (retained) await dismissOpenItem(retained.key)
  } catch (error) {
    notify.error(archived ? 'Archive session failed' : 'Unarchive session failed', getErrorMessage(error))
  }
}

/** Pin or unpin an indexed session in host storage. */
export async function pinSession(folderPath: string, sessionId: string, pinned: boolean): Promise<void> {
  try {
    await setSessionPinned(normalizeAbsolutePath(folderPath), sessionId, pinned)
  } catch (error) {
    notify.error(pinned ? 'Pin session failed' : 'Unpin session failed', getErrorMessage(error))
  }
}

/** Close a retained chat from the sidebar. */
export async function closeOpenItem(item: OpenItem): Promise<boolean> {
  const current = getOpenItem(item.key)
  if (!current) return false
  const { folderPath, sessionId } = current
  if (current.isChild !== true && sessionId && !(await closeChatIfLive(folderPath, sessionId))) return false
  await dismissOpenItem(current.key)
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
  const releasedFiles = new Map<TextTab, string>()
  const overlapsClaim = (tab: TextTab) => tab.claimPath !== undefined && overlaps(tab.claimPath)
  const affectedTab = (tab: RightTab) =>
    within(tab.folderPath) ||
    (tab.kind === 'text' &&
      tab.target.kind === 'disk' &&
      (releasedFiles.has(tab) || overlaps(tab.target.path) || overlapsClaim(tab)))
  const consent: DiscardConsent = new Map()
  const releasedFolders = new Set<string>()
  let releasedFocus: { path: string; selection: number } | undefined
  let succeeded = false

  async function preflight(): Promise<{ tabs: Set<RightTab>; items: Map<string, OpenItem> } | null> {
    for (;;) {
      const tabs = getAllRightTabs().filter(affectedTab)
      const closing = new Set(tabs.map((tab) => tab.id))
      const unchecked = tabs.find((tab): tab is TextTab => tab.kind === 'text' && !canDiscard(tab, consent, closing))
      if (unchecked) {
        if (!(await confirmDiscard(unchecked, consent))) return null
        continue // Tabs and edit generations can change while the dialog is open.
      }

      await clearActiveProject(overlaps, async (path) => {
        releasedFocus = { path, selection: getSelectionRevision() }
        await releaseFolder(path)
        releasedFolders.add(path)
      })
      for (const tab of tabs) {
        if (tab.kind !== 'text' || !overlapsClaim(tab)) continue
        const path = await releaseRightTabClaim(tab)
        if (path) releasedFiles.set(tab, path)
      }

      // Daemon path RPCs can own folders even without an explicit focus claim.
      const items = getOpenItems().filter((item) => within(item.folderPath))
      for (const path of new Set([
        ...roots,
        ...tabs.map((tab) => tab.folderPath).filter(within),
        ...items.map((item) => item.folderPath)
      ])) {
        if (releasedFolders.has(path) || (platform.native && !splitRemotePath(path))) continue
        await releaseFolder(path)
        releasedFolders.add(path)
      }

      const currentTabs = getAllRightTabs().filter(affectedTab)
      const focus = getActiveFolderPath()
      if (focus && overlaps(focus)) continue
      const currentClosing = new Set(currentTabs.map((tab) => tab.id))
      if (
        currentTabs.some(
          (tab) => !canDiscard(tab, consent, currentClosing) || (tab.kind === 'text' && overlapsClaim(tab))
        )
      )
        continue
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
        invalidateSessionIndexes(within)
        releaseChatModels(within)
      }
      const closing = new Set([...checked.tabs].filter((tab) => getRightTab(tab.id) === tab).map((tab) => tab.id))
      await closeRightTabs((tab) => checked.tabs.has(tab) && canDiscard(tab, consent, closing))
      // The host drains PTYs and LSP; do not send Stop a second time from the client.
      for (const tab of checked.tabs) {
        if (tab.kind === 'terminal' && getRightTab(tab.id) !== tab) terminals.release(tab.folderPath, tab.runId)
      }
      dismissItems((item) => checked.items.get(item.key)?.sessionId === item.sessionId)
      if (getAllRightTabs().some((tab) => affectedTab(tab) && !canDiscard(tab, consent))) {
        notify.warning('Unsaved editors kept open', 'Edits made during the worktree operation were not discarded.')
      }
      return result
    }
  } finally {
    for (const [tab, path] of releasedFiles) {
      if (succeeded && options?.removing && within(path)) continue
      try {
        await restoreRightTabClaim(tab, path)
      } catch (error) {
        notify.warning('Could not restore file claim', `${path}: ${getErrorMessage(error)}`)
      }
    }
    const focus = releasedFocus
    if (focus && (!succeeded || !within(focus.path))) {
      await setActiveProject(focus.path, () => {}, {
        when: () => getActiveFolderPath() === null && getSelectionRevision() === focus.selection
      })
    }
  }
}
