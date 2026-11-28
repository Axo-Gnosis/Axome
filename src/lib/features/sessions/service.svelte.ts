import { getHarness, launchLabel } from '$lib/features/sessions/harnesses/catalog'
import { getHarnessListing, getLaunchOptions } from '$lib/features/sessions/harnesses/state.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { isProcessLive, type SessionTab, type TabId } from '$lib/features/workbench/model'
import { addChatTab, addSessionTab, getTabs, setActiveTab } from '$lib/features/workbench/state.svelte'
import { closeTabWithChecks } from '$lib/features/workbench/tabActions.svelte'
import type { ChatPart, IndexedSession } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { getChatLiveSummary } from '$lib/features/chat/summaries.svelte'
import { isChatBusy } from '$lib/features/chat/summary'
import * as chats from '$lib/features/chat/registry'
import type { SessionItem } from './items'
import { setSessionArchived } from './state.svelte'

/** Open a dormant tab; the terminal surface starts it on activation. */
export function startSession(folderPath: string, harnessId: string, preset: string | null): TabId {
  const title =
    launchLabel(getHarness(folderPath, harnessId)?.label ?? harnessId, preset) + (preset === null ? ' session' : '')
  return addSessionTab(folderPath, { harnessId, preset, title, sessionId: null })
}

/** Live agents above one share the folder's working tree. */
export function countLiveAgents(folderPath: string): number {
  return getTabs().filter((tab) => {
    if (tab.folderPath !== folderPath) return false
    if (tab.kind === 'session') return isProcessLive(tab.status)
    if (tab.kind === 'chat') {
      const summary = getChatLiveSummary(folderPath, tab.sessionId)
      return summary ? isChatBusy(summary) : tab.status === 'running'
    }
    return false
  }).length
}

function findHarnessSessionTab(folderPath: string, harnessId: string, sessionId: string): SessionTab | undefined {
  return getTabs().find(
    (tab): tab is SessionTab =>
      tab.folderPath === folderPath &&
      tab.kind === 'session' &&
      tab.harnessId === harnessId &&
      tab.sessionId === sessionId
  )
}

function sessionLaunchPreset(folderPath: string, session: IndexedSession): string | null {
  const source = session.source
  if (source.kind !== 'harness') return null
  const configured = getHarnessListing(folderPath).default_preset
  if (configured !== null) {
    const slash = configured.indexOf('/')
    const harnessId = slash < 0 ? configured : configured.slice(0, slash)
    const preset = slash < 0 ? null : configured.slice(slash + 1)
    if (harnessId === source.harnessId && source.presets.includes(preset)) return preset
  }
  return source.presets[0]
}

function openIndexedSession(folderPath: string, session: IndexedSession, preset: string | null): void {
  const source = session.source
  if (source.kind === 'axo') {
    openChatSession(folderPath, session.sessionId, session.title ?? 'Untitled Chat')
    return
  }
  const tab = findHarnessSessionTab(folderPath, source.harnessId, session.sessionId)
  if (tab) {
    setActiveTab(tab.id)
    return
  }
  const option = getLaunchOptions(folderPath).find(
    (option) => option.harness.id === source.harnessId && option.preset === preset
  )
  if (option?.status?.status !== 'connected') {
    const label = launchLabel(getHarness(folderPath, source.harnessId)?.label ?? source.harnessId, preset)
    notify.error(`${label} unavailable`, `Install or enable ${label} in Settings → Harnesses first.`)
    return
  }
  addSessionTab(folderPath, {
    harnessId: source.harnessId,
    preset,
    title: session.title ?? 'Untitled Session',
    sessionId: session.sessionId
  })
}

/** Focus an open session's tab, or open an indexed session with its resolved or explicit preset. */
export function openSessionItem(folderPath: string, item: SessionItem, presetOverride?: string | null): void {
  if (item.tab) {
    setActiveTab(item.tab.id)
    return
  }
  if (item.indexed) {
    const preset = presetOverride !== undefined ? presetOverride : sessionLaunchPreset(folderPath, item.indexed)
    openIndexedSession(folderPath, item.indexed, preset)
  }
}

/** Archive or unarchive an indexed session; archiving an open tab closes it first. */
export async function archiveSessionItem(folderPath: string, item: SessionItem, archived: boolean): Promise<void> {
  if (!item.indexed || !item.sessionId) return
  if (archived && item.tab) {
    if (item.tab.locked) {
      notify.warning('Tab is locked', 'Unlock the tab before archiving this session.')
      return
    }
    const closed = await closeTabWithChecks(item.tab.id)
    if (!closed) return
  }
  try {
    await setSessionArchived(folderPath, item.harnessId, item.sessionId, archived)
  } catch (err) {
    notify.error(archived ? 'Archive session failed' : 'Unarchive session failed', getErrorMessage(err))
  }
}

/** Opens a new chat tab; a `seed` is sent as its first message once the session attaches. */
export function newChat(folderPath: string, seed?: ChatPart[]): TabId {
  const tabId = addChatTab(folderPath, { sessionId: null, title: 'New Chat' })
  if (seed) chats.getOrCreate(tabId).seed = seed
  setActiveTab(tabId)
  return tabId
}

export function openChatSession(folderPath: string, sessionId: string, title: string): TabId {
  const existing = getTabs().find(
    (tab) => tab.kind === 'chat' && tab.folderPath === folderPath && tab.sessionId === sessionId
  )
  const tabId = existing?.id ?? addChatTab(folderPath, { sessionId, title })
  setActiveTab(tabId)
  return tabId
}
