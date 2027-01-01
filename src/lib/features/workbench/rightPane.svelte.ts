// Project-local tabs and the single commit path for opening a right-pane tab.
import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import {
  agentChatEntryKey,
  diffSourcesEqual,
  generateTabId,
  type AgentChatTab,
  type BrowserTab,
  type DiffSource,
  type DiffTab,
  type OpenDiffSource,
  type PaneLayout,
  type RightPane,
  type RightTab,
  type TabId,
  type TerminalTab,
  type TextTab
} from '$lib/features/workbench/model'
import { loadRightPanes, saveRightPanes } from '$lib/features/workbench/persistence'
import {
  forgetTab,
  isTextSurfaceDirty,
  retainTextTab,
  moveTextBuffer
} from '$lib/features/workbench/surfaces/text/buffers.svelte'
import { platform } from '$lib/platform'
import { isPathWithin } from '$lib/utils/paths'
import { isMobile } from '$lib/utils/viewport.svelte'
import type { HostId } from '$lib/utils/location'
import type { TerminalStatus, TerminalViewPatch } from '$lib/features/terminal/behaviors'
import { terminalItemKey, type TerminalDescriptor } from '$lib/features/terminal/identity'
import { isAbsoluteDocumentPath, textProjectFile, textTargetName, type DiskTarget, type TextTarget } from './document'
import * as chats from '$lib/features/chat/registry'
import { commitActivation } from './activation.svelte'

const EMPTY_PANE: RightPane = {
  tabs: [],
  activeTabId: null,
  layout: 'chat'
}

let rightPanes = $state<Record<string, RightPane>>({})
let untitledCounter = 0
let nextRevealNonce = 0

function resolvePaneKey(folderPath?: string | null): string | null {
  return folderPath ?? getActiveFolderPath()
}

function readPane(key: string | null): RightPane {
  if (!key) return EMPTY_PANE
  return rightPanes[key] ?? EMPTY_PANE
}

function persistPanes(): void {
  saveRightPanes(() => rightPanes)
}

function commitPanes(next: Record<string, RightPane>, reactivatedFolder?: string): void {
  const previous = getActiveRightTab()
  rightPanes = next
  // Preview replacement and rename can change the target while keeping the tab ID.
  commitActivation(previous, getActiveRightTab(), reactivatedFolder === getActiveFolderPath())
}

function writePane(key: string, next: RightPane, reactivate = false): void {
  commitPanes({ ...rightPanes, [key]: next }, reactivate ? key : undefined)
  persistPanes()
}

interface TabLocation {
  key: string
  pane: RightPane
  tab: RightTab
  index: number
}

function findPaneForTab(tabId: TabId): TabLocation | null {
  for (const [key, pane] of Object.entries(rightPanes)) {
    const index = pane.tabs.findIndex((t) => t.id === tabId)
    if (index >= 0) return { key, pane, tab: pane.tabs[index], index }
  }
  return null
}

// Serialize saves with path events and tab changes so a delayed write cannot retarget a replacement tab.
let fileMutations = Promise.resolve()

function queueFileMutation<T>(run: () => T | Promise<T>): Promise<T> {
  const result = fileMutations.then(run)
  fileMutations = result.then(
    () => {},
    () => {}
  )
  return result
}

export function getRightTab(tabId: TabId): RightTab | undefined {
  return findPaneForTab(tabId)?.tab
}

function retainAgentChatTab(tab: AgentChatTab): void {
  const { folderPath, sessionId, rootSessionId, label } = tab
  chats.ensureEntry({
    key: agentChatEntryKey(folderPath, sessionId),
    kind: 'chat',
    folderPath,
    sessionId,
    rootSessionId,
    isChild: true,
    title: label
  })
}

export function restoreRightPanes(): void {
  const saved = loadRightPanes()
  for (const pane of Object.values(saved)) {
    for (const tab of pane.tabs) {
      if (tab.kind === 'text') retainTextTab(tab)
      else if (tab.kind === 'agentChat') retainAgentChatTab(tab)
    }
  }
  commitPanes(saved)
}

function getRightPane(folderPath?: string | null): RightPane {
  return readPane(resolvePaneKey(folderPath))
}

export function getRightTabs(folderPath?: string | null): RightTab[] {
  return getRightPane(folderPath).tabs
}

export function getAllRightTabs(): RightTab[] {
  return Object.values(rightPanes).flatMap((pane) => pane.tabs)
}

/** Folders that have open right-pane tabs in this window. */
export function getOpenTabFolders(): string[] {
  return Object.entries(rightPanes).flatMap(([key, pane]) => (pane.tabs.length ? [key] : []))
}

export function getActiveRightTab(folderPath?: string | null): RightTab | null {
  const pane = getRightPane(folderPath)
  if (!pane.activeTabId) return null
  return pane.tabs.find((t) => t.id === pane.activeTabId) ?? null
}

export function getActiveTextFilePath(folderPath?: string): string | null {
  const tab = getActiveRightTab(folderPath)
  return tab?.kind === 'text' && tab.target.kind === 'disk' ? textProjectFile(tab) : null
}

export function getPaneLayout(folderPath?: string | null): PaneLayout {
  const pane = getRightPane(folderPath)
  return pane.tabs.length > 0 ? pane.layout : 'chat'
}

/** Effective layout for the current viewport: mobile never splits chat and tabs side by side. */
export function getEffectivePaneLayout(folderPath?: string | null): PaneLayout {
  const layout = getPaneLayout(folderPath)
  return isMobile() && layout === 'split' ? 'tabs' : layout
}

export function setPaneLayout(layout: PaneLayout, folderPath?: string | null): void {
  const key = resolvePaneKey(folderPath)
  if (!key) return
  const pane = readPane(key)
  const next = pane.tabs.length > 0 ? layout : 'chat'
  if (pane.layout === next) return
  writePane(key, { ...pane, layout: next })
}

/** Ensure the chat pane is visible when selecting a chat while tabs cover it. */
export function revealChatPane(folderPath?: string | null): void {
  if (getEffectivePaneLayout(folderPath) === 'tabs') {
    setPaneLayout(isMobile() ? 'chat' : 'split', folderPath)
  }
}

/** Toggle between chat-only and showing tabs (split on desktop, full-width tabs on mobile). */
export function toggleChatExpanded(folderPath?: string | null): void {
  setPaneLayout(getEffectivePaneLayout(folderPath) === 'chat' ? (isMobile() ? 'tabs' : 'split') : 'chat', folderPath)
}

/** Toggle between full-width tabs and showing chat (split on desktop, full-width chat on mobile). */
export function toggleTabsExpanded(folderPath?: string | null): void {
  setPaneLayout(getEffectivePaneLayout(folderPath) === 'tabs' ? (isMobile() ? 'chat' : 'split') : 'tabs', folderPath)
}

function activateTab(key: string, pane: RightPane, tabId: TabId, promoted = false): void {
  const layout = pane.layout === 'chat' ? 'split' : pane.layout
  if (pane.activeTabId !== tabId || pane.layout !== layout) {
    writePane(key, { ...pane, activeTabId: tabId, layout }, true)
  } else {
    commitPanes(rightPanes, key)
    if (promoted) persistPanes()
  }
}

export function setActiveRightTab(tabId: TabId): void {
  const found = findPaneForTab(tabId)
  if (found) activateTab(found.key, found.pane, tabId)
}

export function promoteRightTab(tabId: TabId): void {
  const tab = getRightTab(tabId)
  if (!tab?.temporary) return
  tab.temporary = false
  persistPanes()
}

export function promoteRightTabWhenReady(open: Promise<TabId | null> | null): void {
  // The initiating click owns error reporting; double-click only pins its result.
  void open?.then(
    (id) => {
      if (id) promoteRightTab(id)
    },
    () => {}
  )
}

type TabSlot<T extends RightTab> =
  { kind: 'reuse'; occupant: T } | { kind: 'replace'; occupant: RightTab } | { kind: 'append'; occupant?: undefined }

type TabPlan<T extends RightTab> = TabSlot<T> & { key: string; pane: RightPane; index: number }

function planTab<T extends RightTab>(
  key: string,
  temporary: boolean,
  matches?: (tab: RightTab) => tab is T
): TabPlan<T> {
  const pane = readPane(key)
  if (!temporary && !matches) return { key, pane, index: pane.tabs.length, kind: 'append' }

  let preview: TabPlan<T> | undefined
  for (const [index, tab] of pane.tabs.entries()) {
    if (matches?.(tab)) return { key, pane, index, kind: 'reuse', occupant: tab }
    if (!preview && temporary && tab.temporary && !(tab.kind === 'text' && isTextSurfaceDirty(tab.id))) {
      preview = { key, pane, index, kind: 'replace', occupant: tab }
      if (!matches) return preview
    }
  }
  return preview ?? { key, pane, index: pane.tabs.length, kind: 'append' }
}

function commitTab(plan: TabPlan<RightTab>, tab: RightTab): TabId {
  const tabs = [...plan.pane.tabs]
  if (plan.kind === 'replace' && plan.occupant.kind === 'text') forgetTab(plan.occupant)
  tabs[plan.index] = tab
  if (tab.kind === 'text') retainTextTab(tab)
  else if (tab.kind === 'agentChat') retainAgentChatTab(tab)
  writePane(
    plan.key,
    { ...plan.pane, tabs, activeTabId: tab.id, layout: plan.pane.layout === 'chat' ? 'split' : plan.pane.layout },
    plan.kind === 'reuse'
  )
  return tab.id
}

export function openTextTab(
  folderPath: string,
  target: Exclude<TextTarget, { kind: 'untitled' }>,
  { temporary = true }: { temporary?: boolean } = {}
): Promise<TabId> {
  const path = target.kind === 'disk' ? target.path : null
  if (path !== null && (!isAbsoluteDocumentPath(path) || !textTargetName(target))) {
    return Promise.reject(new Error(`Invalid disk file path: ${path}`))
  }
  const matches = (tab: RightTab): tab is TextTab =>
    tab.kind === 'text' &&
    (target.kind === 'disk'
      ? tab.target.kind === 'disk' && tab.target.path === target.path
      : tab.target.kind === 'snapshot' &&
        tab.target.gitRef === target.gitRef &&
        tab.target.filePath === target.filePath)

  return queueFileMutation(() => {
    const plan = planTab(folderPath, temporary, matches)
    if (plan.kind === 'reuse') {
      const existing = plan.occupant
      const promoted = !temporary && existing.temporary
      if (promoted) existing.temporary = false
      let readOnlyChanged = false
      if (
        target.kind === 'disk' &&
        target.readOnly &&
        existing.target.kind === 'disk' &&
        !existing.target.readOnly &&
        !isTextSurfaceDirty(existing.id)
      ) {
        existing.target = { ...existing.target, readOnly: true }
        readOnlyChanged = true
      }
      activateTab(folderPath, plan.pane, existing.id, promoted || readOnlyChanged)
      return existing.id
    }
    return commitTab(plan, {
      kind: 'text',
      id:
        path !== null && plan.kind === 'replace' && plan.occupant.kind === 'text' ? plan.occupant.id : generateTabId(),
      folderPath,
      target,
      temporary
    })
  })
}

export function createUntitledTextTab(folderPath: string, extension = ''): TabId {
  return commitTab(planTab(folderPath, false), {
    kind: 'text',
    id: generateTabId(),
    folderPath,
    target: { kind: 'untitled', name: 'Untitled-' + ++untitledCounter + extension },
    temporary: false
  })
}

/** Reveal the run's tab or add one. `replace` swaps another tab's run in place; null if it is gone. */
export function openTerminalTab(
  descriptor: TerminalDescriptor,
  status: TerminalStatus,
  replace?: TerminalTab
): TabId | null {
  const { folderPath, runId } = descriptor
  let plan: TabPlan<TerminalTab>
  if (replace) {
    const found = findPaneForTab(replace.id)
    if (found?.tab !== replace || found.key !== folderPath) return null
    plan = { key: found.key, pane: found.pane, index: found.index, kind: 'replace', occupant: replace }
  } else {
    const key = terminalItemKey(folderPath, runId)
    plan = planTab(
      folderPath,
      false,
      (tab): tab is TerminalTab => tab.kind === 'terminal' && terminalItemKey(tab.folderPath, tab.runId) === key
    )
    if (plan.kind === 'reuse') {
      activateTab(folderPath, plan.pane, plan.occupant.id)
      return plan.occupant.id
    }
  }
  return commitTab(plan, {
    ...descriptor,
    id: replace?.id ?? generateTabId(),
    temporary: false,
    status,
    exitCode: null
  })
}

/** Apply a stream report to the tab that shows this run. */
export function updateTerminalTab(folderPath: string, runId: string, patch: TerminalViewPatch): void {
  const tab = readPane(folderPath).tabs.find((t): t is TerminalTab => t.kind === 'terminal' && t.runId === runId)
  if (!tab) return
  if ('label' in patch) tab.label = patch.label
  else {
    tab.exitCode = patch.status === 'exited' ? (patch.exitCode ?? tab.exitCode) : null
    tab.status = patch.status
  }
}

export function openDiffTab(
  folderPath: string,
  input: OpenDiffSource,
  initialFile: string | null = null,
  temporary = true
): TabId {
  const key = folderPath
  const source: DiffSource =
    input.kind === 'working' || input.kind === 'chat' ? { ...input, revealNonce: ++nextRevealNonce } : input
  const clipboard = source.kind === 'compare' && source.left.kind === 'clipboard'
  const plan = planTab(key, temporary && source.kind !== 'compare', (tab): tab is DiffTab => {
    if (tab.kind !== 'diff') return false
    if (clipboard) {
      return (
        tab.source.kind === 'compare' &&
        tab.source.left.kind === 'clipboard' &&
        tab.source.right.path === source.right.path
      )
    }
    return diffSourcesEqual(tab.source, source)
  })
  const existing = plan.kind === 'reuse' ? plan.occupant : undefined
  return commitTab(plan, {
    kind: 'diff',
    id: existing?.id ?? generateTabId(),
    folderPath: key,
    source,
    initialFile: clipboard ? initialFile : (initialFile ?? existing?.initialFile ?? null),
    temporary: source.kind !== 'compare' && temporary && (existing?.temporary ?? true)
  })
}

function retargetTextRightTab(found: TabLocation, target: DiskTarget, moved = false): void {
  const tab = found.tab
  if (tab.kind !== 'text' || (tab.target.kind === 'disk' && target.path === tab.target.path)) return
  const nextTab: TextTab = { ...tab, target }
  if (moved) moveTextBuffer(tab, nextTab)
  else {
    forgetTab(tab)
    retainTextTab(nextTab)
  }
  const tabs = [...found.pane.tabs]
  tabs[found.index] = nextTab
  writePane(found.key, { ...found.pane, tabs })
}

export function writeTextRightTab(tabId: TabId, target: DiskTarget, write: () => Promise<void>): Promise<void> {
  const source = getRightTab(tabId)
  const getCurrent = () => {
    const found = findPaneForTab(tabId)
    if (!found || found.tab !== source || found.tab.kind !== 'text' || found.tab.target.kind === 'snapshot') {
      throw new Error('The editor changed before the file could be saved.')
    }
    return found
  }
  return queueFileMutation(async () => {
    getCurrent()
    await write()
    retargetTextRightTab(getCurrent(), target)
  })
}

export function moveTextRightTabs(oldPath: string, newPath: string): Promise<void> {
  return queueFileMutation(() => {
    for (const tab of getAllRightTabs()) {
      if (tab.kind !== 'text' || tab.target.kind !== 'disk' || !isPathWithin(oldPath, tab.target.path)) continue
      const path = newPath + tab.target.path.slice(oldPath.length)
      const found = findPaneForTab(tab.id)
      if (found) retargetTextRightTab(found, { kind: 'disk', path }, true)
    }
  })
}

export function removeTextRightTabs(root: string): Promise<void> {
  // Dirty buffers can still recreate the file on save.
  return closeRightTabs(
    (tab) =>
      tab.kind === 'text' &&
      tab.target.kind === 'disk' &&
      isPathWithin(root, tab.target.path) &&
      !isTextSurfaceDirty(tab.id)
  )
}

export async function closeRightTab(tab: RightTab, beforeClose: () => boolean): Promise<boolean> {
  const close = () => {
    const found = findPaneForTab(tab.id)
    if (!found || found.tab !== tab || !beforeClose()) return false
    removeTabs(found.key, found.pane, (current) => current === tab)
    return true
  }
  return tab.kind === 'text' ? queueFileMutation(close) : close()
}

function removeTabs(key: string, pane: RightPane, matches: (tab: RightTab) => boolean): void {
  const tabs: RightTab[] = []
  let activeIndex: number | undefined
  for (const tab of pane.tabs) {
    if (!matches(tab)) {
      tabs.push(tab)
      continue
    }
    if (tab.id === pane.activeTabId) activeIndex = tabs.length
    if (tab.kind === 'text') forgetTab(tab)
    else if (tab.kind === 'agentChat') chats.releaseEntry(agentChatEntryKey(tab.folderPath, tab.sessionId))
    else if (tab.kind === 'browser') void platform.native?.browser?.close(tab.id).catch(() => {})
  }
  if (tabs.length !== pane.tabs.length) {
    writePane(key, {
      ...pane,
      tabs,
      activeTabId:
        activeIndex === undefined ? pane.activeTabId : (tabs[Math.min(activeIndex, tabs.length - 1)]?.id ?? null),
      layout: tabs.length > 0 ? pane.layout : 'chat'
    })
  }
}

export function openAgentChatTab(folderPath: string, sessionId: string, rootSessionId: string, label: string): TabId {
  const plan = planTab(
    folderPath,
    false,
    (tab): tab is AgentChatTab =>
      tab.kind === 'agentChat' && tab.folderPath === folderPath && tab.sessionId === sessionId
  )
  if (plan.kind === 'reuse') {
    retainAgentChatTab(plan.occupant)
    activateTab(folderPath, plan.pane, plan.occupant.id)
    return plan.occupant.id
  }
  return commitTab(plan, {
    kind: 'agentChat',
    id: generateTabId(),
    folderPath,
    sessionId,
    rootSessionId,
    label,
    temporary: false
  })
}

export function openBrowserTab(
  folderPath: string,
  options: { url: string; title?: string; displayUrl?: string; fileHost?: HostId | null; reuseUrl?: boolean }
): TabId {
  const url = options.url
  const title = options.title ?? ''
  const plan = planTab(
    folderPath,
    false,
    (tab): tab is BrowserTab =>
      Boolean(options.reuseUrl) &&
      Boolean(url) &&
      url !== 'about:blank' &&
      tab.kind === 'browser' &&
      tab.folderPath === folderPath &&
      tab.url === url &&
      (options.fileHost === undefined || tab.fileHost === options.fileHost)
  )
  if (plan.kind === 'reuse') {
    const occupant = plan.occupant
    let persist = false
    if (title && occupant.title !== title) {
      occupant.title = title
      persist = true
    }
    if (options.displayUrl !== undefined && occupant.displayUrl !== options.displayUrl) {
      occupant.displayUrl = options.displayUrl || undefined
      persist = true
    }
    if (options.fileHost !== undefined && occupant.fileHost !== options.fileHost) {
      occupant.fileHost = options.fileHost
      persist = true
    }
    if (/^file:\/\//i.test(url)) {
      occupant.reloadNonce = (occupant.reloadNonce ?? 0) + 1
    }
    if (persist) persistPanes()
    activateTab(folderPath, plan.pane, occupant.id)
    return occupant.id
  }
  return commitTab(plan, {
    kind: 'browser',
    id: generateTabId(),
    folderPath,
    url,
    title,
    ...(options.displayUrl ? { displayUrl: options.displayUrl } : {}),
    ...(options.fileHost !== undefined ? { fileHost: options.fileHost } : {}),
    temporary: false
  })
}

export function updateBrowserTab(
  folderPath: string,
  id: TabId,
  patch: { url?: string; title?: string; displayUrl?: string | null; fileHost?: HostId | null }
): void {
  const tab = readPane(folderPath).tabs.find((t): t is BrowserTab => t.kind === 'browser' && t.id === id)
  if (!tab) return
  let persist = false
  if (patch.url !== undefined && patch.url !== tab.url) {
    tab.url = patch.url
    persist = true
  }
  if (patch.title !== undefined && patch.title !== tab.title) {
    tab.title = patch.title
    persist = true
  }
  if (patch.displayUrl !== undefined) {
    const nextDisplay = patch.displayUrl || undefined
    if (nextDisplay !== tab.displayUrl) {
      tab.displayUrl = nextDisplay
      persist = true
    }
  }
  if (patch.fileHost !== undefined && patch.fileHost !== tab.fileHost) {
    tab.fileHost = patch.fileHost
    persist = true
  }
  if (persist) persistPanes()
}

export function closeChatTabs(folderPath: string, sessionId: string): void {
  const pane = rightPanes[folderPath]
  if (!pane) return
  removeTabs(
    folderPath,
    pane,
    (tab) =>
      (tab.kind === 'agentChat' && (tab.rootSessionId === sessionId || tab.sessionId === sessionId)) ||
      (tab.kind === 'diff' && tab.source.kind === 'chat' && tab.source.sessionId === sessionId)
  )
}

export function closeRightTabs(matches: (tab: RightTab) => boolean): Promise<void> {
  return queueFileMutation(() => {
    for (const [key, pane] of Object.entries(rightPanes)) removeTabs(key, pane, matches)
  })
}
