// Project-local tabs and the single commit path for opening a right-pane tab.
import { platform } from '$lib/platform'
import { notify } from '$lib/features/notifications/state.svelte'
import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import {
  diffSourcesEqual,
  generateTabId,
  type DiffSource,
  type DiffTab,
  type OpenDiffSource,
  type ProjectRightPane,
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
import { getErrorMessage, logClientError } from '$lib/utils/client-error'
import { isPathWithin, splitRemotePath } from '$lib/utils/paths'
import type { TerminalStatus, TerminalViewPatch } from '$lib/features/terminal/behaviors'
import { terminalItemKey, type TerminalDescriptor } from '$lib/features/terminal/identity'
import { isAbsoluteDocumentPath, textProjectFile, textTargetName, type DiskTarget, type TextTarget } from './document'
import { commitActivation } from './activation.svelte'

export { getActivationSeq } from './activation.svelte'

const EMPTY_PANE: ProjectRightPane = {
  tabs: [],
  activeTabId: null,
  splitOpen: false,
  workMode: false
}

let rightPanes = $state<Record<string, ProjectRightPane>>({})
let untitledCounter = 0
let nextRevealNonce = 0

function resolvePaneKey(folderPath?: string | null): string | null {
  return folderPath ?? getActiveFolderPath()
}

function readPane(key: string | null): ProjectRightPane {
  if (!key) return EMPTY_PANE
  return rightPanes[key] ?? EMPTY_PANE
}

function persistPanes(): void {
  saveRightPanes(() => rightPanes)
}

function commitPanes(next: Record<string, ProjectRightPane>, reactivatedFolder?: string): void {
  const previous = getActiveRightTab()
  rightPanes = next
  // Preview replacement and rename can change the target while keeping the tab ID.
  commitActivation(previous, getActiveRightTab(), reactivatedFolder === getActiveFolderPath())
}

function writePane(key: string, next: ProjectRightPane, reactivate = false): void {
  commitPanes({ ...rightPanes, [key]: next }, reactivate ? key : undefined)
  persistPanes()
}

interface TabLocation {
  key: string
  pane: ProjectRightPane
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

// Serialize native bookkeeping within this window. Each live tab contributes one
// reference; native code resolves aliases and drops the key at zero.
let fileClaimQueue = Promise.resolve()

function queueFileClaims<T>(run: () => Promise<T>): Promise<T> {
  const result = fileClaimQueue.then(run)
  fileClaimQueue = result.then(
    () => {},
    () => {}
  )
  return result
}

let pendingFileMutations = 0

function queueFileMutation<T>(run: () => Promise<T>): Promise<T> {
  pendingFileMutations += 1
  return queueFileClaims(async () => {
    try {
      return await run()
    } finally {
      pendingFileMutations -= 1
    }
  })
}

async function acquireFileClaim(path: string): Promise<string | undefined> {
  const native = platform.native
  if (!native) return
  await native.files.claimFile(path)
  return path
}

async function releaseFileClaim(claimPath: string): Promise<void> {
  try {
    await platform.native?.files.releaseFile(claimPath)
  } catch (error) {
    logClientError('file claim release failed', { claimPath, error })
  }
}

export function getRightTab(tabId: TabId): RightTab | undefined {
  return findPaneForTab(tabId)?.tab
}

export async function restoreRightPanes(): Promise<void> {
  const saved = loadRightPanes()
  await queueFileClaims(async () => {
    await Promise.all(
      Object.values(saved).map(async (pane) => {
        const tabs = await Promise.all(
          pane.tabs.map(async (tab) => {
            if (!platform.native || tab.kind !== 'text' || tab.target.kind !== 'disk') return tab
            try {
              return { ...tab, claimPath: await acquireFileClaim(tab.target.path) }
            } catch (error) {
              notify.error('Could not restore file', `${textTargetName(tab.target)}: ${getErrorMessage(error)}`)
              return null
            }
          })
        )
        pane.tabs = tabs.filter((tab) => tab !== null)
        if (!pane.tabs.some((tab) => tab.id === pane.activeTabId)) pane.activeTabId = pane.tabs.at(-1)?.id ?? null
        pane.splitOpen &&= pane.tabs.length > 0
        for (const tab of pane.tabs) if (tab.kind === 'text') retainTextTab(tab)
      })
    )
    commitPanes(saved)
  })
}

export function getRightPane(folderPath?: string | null): ProjectRightPane {
  return readPane(resolvePaneKey(folderPath))
}

export function getRightTabs(folderPath?: string | null): RightTab[] {
  return getRightPane(folderPath).tabs
}

export function getAllRightTabs(): RightTab[] {
  return Object.values(rightPanes).flatMap((pane) => pane.tabs)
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

export function getOpenPaneFolders(): string[] {
  return Object.entries(rightPanes)
    .filter(([, pane]) => pane.tabs.length > 0)
    .map(([key]) => key)
}

/** A text tab in any pane of this window that edits `path`, preferring the visible project's. */
export function findDiskTab(path: string): TextTab | undefined {
  const tabs = getAllRightTabs().filter(
    (tab): tab is TextTab => tab.kind === 'text' && tab.target.kind === 'disk' && tab.target.path === path
  )
  return tabs.find((tab) => tab.folderPath === getActiveFolderPath()) ?? tabs[0]
}

export function isSplitOpen(): boolean {
  return getRightPane().splitOpen
}

export function isWorkMode(): boolean {
  return getRightPane().workMode
}

export function toggleSplit(folderPath?: string | null): void {
  const key = resolvePaneKey(folderPath)
  if (!key) return
  const pane = readPane(key)
  writePane(key, { ...pane, splitOpen: !pane.splitOpen })
}

export function toggleWorkMode(folderPath?: string | null): void {
  const key = resolvePaneKey(folderPath)
  if (!key) return
  const pane = readPane(key)
  writePane(key, { ...pane, workMode: !pane.workMode })
}

function activateTab(key: string, pane: ProjectRightPane, tabId: TabId, promoted = false): void {
  if (pane.activeTabId !== tabId || !pane.splitOpen) {
    writePane(key, { ...pane, activeTabId: tabId, splitOpen: true }, true)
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
  | { kind: 'reuse'; occupant: T; temporary: boolean; dirty: boolean }
  | { kind: 'replace'; occupant: RightTab }
  | { kind: 'append'; occupant?: undefined }

type TabPlan<T extends RightTab> = TabSlot<T> & { key: string; pane: ProjectRightPane; index: number }

function planTab<T extends RightTab>(
  key: string,
  temporary: boolean,
  matches?: (tab: RightTab) => tab is T
): TabPlan<T> {
  const pane = readPane(key)
  if (!temporary && !matches) return { key, pane, index: pane.tabs.length, kind: 'append' }

  let preview: TabPlan<T> | undefined
  for (const [index, tab] of pane.tabs.entries()) {
    const dirty = () => tab.kind === 'text' && isTextSurfaceDirty(tab.id)
    if (matches?.(tab)) {
      return { key, pane, index, kind: 'reuse', occupant: tab, temporary: tab.temporary, dirty: dirty() }
    }
    if (!preview && temporary && tab.temporary && !dirty()) {
      preview = { key, pane, index, kind: 'replace', occupant: tab }
      if (!matches) return preview
    }
  }
  return preview ?? { key, pane, index: pane.tabs.length, kind: 'append' }
}

function samePlan(a: TabPlan<RightTab>, b: TabPlan<RightTab>): boolean {
  return (
    a.key === b.key &&
    a.kind === b.kind &&
    a.index === b.index &&
    a.occupant === b.occupant &&
    (a.kind !== 'reuse' || (b.kind === 'reuse' && a.temporary === b.temporary && a.dirty === b.dirty))
  )
}

function commitTab(plan: TabPlan<RightTab>, tab: RightTab): TabId {
  const tabs = [...plan.pane.tabs]
  if (plan.kind === 'replace') {
    // Cleanup belongs to the outgoing occupant, even when the live preview keeps its mounted ID.
    const claimPath = forgetClosedTab(plan.occupant)
    if (claimPath) void queueFileClaims(() => releaseFileClaim(claimPath))
  }
  tabs[plan.index] = tab
  if (tab.kind === 'text') retainTextTab(tab)
  writePane(plan.key, { ...plan.pane, tabs, activeTabId: tab.id, splitOpen: true }, plan.kind === 'reuse')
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

  return queueFileClaims(async () => {
    for (;;) {
      let plan = planTab(folderPath, temporary, matches)
      const existing = plan.kind === 'reuse' ? plan.occupant : undefined
      let claimPath = existing?.claimPath
      if (path !== null && !claimPath && platform.native) {
        claimPath = await acquireFileClaim(path)
        // Editing, promotion, close, or a diff open can change the slot during admission.
        const current = planTab(folderPath, temporary, matches)
        if (!samePlan(plan, current)) {
          if (claimPath) await releaseFileClaim(claimPath)
          continue
        }
        plan = current
      }
      if (existing) {
        const promoted = !temporary && existing.temporary
        if (promoted) existing.temporary = false
        existing.claimPath = claimPath
        activateTab(folderPath, plan.pane, existing.id, promoted)
        return existing.id
      }
      return commitTab(plan, {
        kind: 'text',
        id:
          path !== null && plan.kind === 'replace' && plan.occupant.kind === 'text'
            ? plan.occupant.id
            : generateTabId(),
        folderPath,
        target,
        claimPath,
        temporary
      })
    }
  })
}

export function createUntitledTextTab(folderPath: string): TabId {
  return commitTab(planTab(folderPath, false), {
    kind: 'text',
    id: generateTabId(),
    folderPath,
    target: { kind: 'untitled', name: 'Untitled-' + ++untitledCounter },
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
    input.kind === 'working' || input.kind === 'turn' ? { ...input, revealNonce: ++nextRevealNonce } : input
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

function retargetTextRightTab(found: TabLocation, target: DiskTarget, claimPath?: string, moved = false): void {
  const tab = found.tab
  if (tab.kind !== 'text') return
  if (tab.target.kind === 'disk' && target.path === tab.target.path) {
    tab.claimPath = claimPath
    return
  }
  const nextTab: TextTab = { ...tab, target, claimPath }
  if (moved) moveTextBuffer(tab, nextTab)
  else {
    forgetTab(tab)
    retainTextTab(nextTab)
  }
  const tabs = [...found.pane.tabs]
  tabs[found.index] = nextTab
  writePane(found.key, { ...found.pane, tabs })
}

/** Claim the destination before Save As or recreating a removed file. */
export function writeTextRightTab(tabId: TabId, target: DiskTarget, write: () => Promise<void>): Promise<void> {
  const source = getRightTab(tabId)
  const getCurrent = () => {
    const found = findPaneForTab(tabId)
    if (!found || found.tab !== source || found.tab.kind !== 'text' || found.tab.target.kind === 'snapshot') {
      throw new Error('The editor changed before the file could be saved.')
    }
    return { ...found, tab: found.tab }
  }
  return queueFileMutation(async () => {
    const { tab: current } = getCurrent()
    const previousClaim = current.claimPath
    const needsClaim = previousClaim !== target.path
    const claimPath = needsClaim ? await acquireFileClaim(target.path) : previousClaim
    let saved = false
    try {
      getCurrent()
      await write()
      retargetTextRightTab(getCurrent(), target, claimPath)
      saved = true
    } finally {
      if (saved && needsClaim && previousClaim) await releaseFileClaim(previousClaim)
      if (!saved && needsClaim && claimPath) await releaseFileClaim(claimPath)
    }
  })
}

export function moveTextRightTabs(getDestination: (path: string, claimPath?: string) => string | null): Promise<void> {
  return queueFileMutation(async () => {
    for (const tab of getAllRightTabs()) {
      if (tab.kind !== 'text' || tab.target.kind !== 'disk') continue
      const destination = getDestination(tab.target.path, tab.claimPath)
      if (!destination) continue
      // The host already transferred the existing claim. The owner stays put.
      const found = findPaneForTab(tab.id)
      const claimPath = tab.claimPath && destination
      if (found) retargetTextRightTab(found, { kind: 'disk', path: destination }, claimPath, true)
    }
  })
}

export function removeTextRightTabs(root: string, releasedClaims?: string[]): Promise<void> {
  const released = releasedClaims && new Set(releasedClaims)
  return queueFileMutation(async () => {
    for (const [key, pane] of Object.entries(rightPanes)) {
      removeTabs(
        key,
        pane,
        (tab) => {
          if (tab.kind !== 'text' || tab.target.kind !== 'disk') return false
          const matches = tab.claimPath && released ? released.has(tab.claimPath) : isPathWithin(root, tab.target.path)
          if (!matches) return false
          // The host already dropped this claim. Dirty buffers can still recreate the file on save.
          tab.claimPath = undefined
          return !isTextSurfaceDirty(tab.id)
        },
        'delete'
      )
    }
  })
}

export function closeRightTab(tab: RightTab, beforeClose: () => boolean): Promise<boolean> {
  const close = async (release: typeof releaseFileClaim): Promise<boolean> => {
    const found = findPaneForTab(tab.id)
    if (!found || found.tab !== tab || !beforeClose()) return false
    const [claimPath] = removeTabs(found.key, found.pane, (current) => current === tab, 'close')
    if (claimPath) await release(claimPath)
    return true
  }
  // A preview claim must not block close, but a save, move, or delete can change which claim the tab owns.
  return tab.kind === 'text' && pendingFileMutations > 0
    ? queueFileClaims(() => close(releaseFileClaim))
    : close((path) => queueFileClaims(() => releaseFileClaim(path)))
}

function forgetClosedTab(tab: RightTab, deleted = false): string | undefined {
  if (tab.kind !== 'text') return
  forgetTab(tab)
  return deleted ? undefined : tab.claimPath
}

function removeTabs(
  key: string,
  pane: ProjectRightPane,
  matches: (tab: RightTab) => boolean,
  reason: 'close' | 'delete'
): string[] {
  const tabs: RightTab[] = []
  const claims: string[] = []
  let activeIndex: number | undefined
  for (const tab of pane.tabs) {
    if (!matches(tab)) {
      tabs.push(tab)
      continue
    }
    if (tab.id === pane.activeTabId) activeIndex = tabs.length
    const claimPath = forgetClosedTab(tab, reason === 'delete')
    if (claimPath) claims.push(claimPath)
  }
  if (tabs.length !== pane.tabs.length) {
    writePane(key, {
      ...pane,
      tabs,
      activeTabId:
        activeIndex === undefined ? pane.activeTabId : (tabs[Math.min(activeIndex, tabs.length - 1)]?.id ?? null),
      splitOpen: tabs.length > 0 && pane.splitOpen
    })
  }
  return claims
}

/** Release a native claim without closing its editor. The caller can restore it if the mutation fails. */
export function releaseRightTabClaim(tab: TextTab): Promise<string | undefined> {
  return queueFileClaims(async () => {
    const path = tab.claimPath
    if (!path || getRightTab(tab.id) !== tab) return
    tab.claimPath = undefined
    try {
      await platform.native?.files.releaseFile(path)
    } catch (error) {
      if (getRightTab(tab.id) === tab && !tab.claimPath) tab.claimPath = path
      throw error
    }
    return path
  })
}

export function restoreRightTabClaim(tab: TextTab, path: string): Promise<void> {
  return queueFileClaims(async () => {
    if (getRightTab(tab.id) !== tab || tab.target.kind !== 'disk' || tab.claimPath) return
    const claim = await acquireFileClaim(path)
    if (getRightTab(tab.id) === tab) tab.claimPath = claim
    else if (claim) await releaseFileClaim(claim)
  })
}

export function closeRightTabs(matches: (tab: RightTab) => boolean): Promise<void> {
  return queueFileClaims(async () => {
    const claims: string[] = []
    for (const [key, pane] of Object.entries(rightPanes)) {
      claims.push(...removeTabs(key, pane, matches, 'close'))
    }
    for (const claim of claims) await releaseFileClaim(claim)
  })
}
