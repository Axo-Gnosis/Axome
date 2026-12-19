import type { ActiveChatItem, ActiveTerminalItem, ProjectActivity, SavedProject } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'
import { normalizeAbsolutePath } from '$lib/utils/paths'
import { projectName } from './paths'

/** One local project card on the Pick Project view. */
export interface ProjectCardData {
  path: string
  name: string
  /** Cached sessions per day, oldest first. */
  dailySessionCounts: ProjectActivity['daily_counts']
  /** Latest known activity timestamp (ms). */
  lastActive: number
  chatCount: number
  terminalCount: number
  activeCount: number
}

const EMPTY_COUNTS: ProjectActivity['daily_counts'] = [0, 0, 0, 0, 0, 0, 0]

/** Merge saved local projects with native axo activity counts and live active work. */
export function buildProjectCards(
  saved: SavedProject[],
  activity: ProjectActivity[],
  activeChats: ActiveChatItem[],
  activeTerminals: ActiveTerminalItem[]
): ProjectCardData[] {
  const activityByPath = new Map(activity.map((project) => [normalizeAbsolutePath(project.path), project]))

  const chatsByPath = new Map<string, number>()
  for (const chat of activeChats) {
    const key = normalizeAbsolutePath(chat.folderPath)
    chatsByPath.set(key, (chatsByPath.get(key) ?? 0) + 1)
  }

  const terminalsByPath = new Map<string, number>()
  for (const terminal of activeTerminals) {
    const key = normalizeAbsolutePath(terminal.folderPath)
    terminalsByPath.set(key, (terminalsByPath.get(key) ?? 0) + 1)
  }

  const projects: ProjectCardData[] = []
  for (const item of saved) {
    if (hostOf(item.path)) continue
    const key = normalizeAbsolutePath(item.path)
    const cached = activityByPath.get(key)
    const dailySessionCounts = cached?.daily_counts ?? EMPTY_COUNTS
    const recentChats = dailySessionCounts.reduce((total, count) => total + count, 0)

    const activeChatCount = chatsByPath.get(key) ?? 0
    const activeTerminalCount = terminalsByPath.get(key) ?? 0
    const activeCount = activeChatCount + activeTerminalCount

    const activityMs = cached ? Date.parse(cached.last_active) : NaN
    const addedMs = Number.isFinite(item.addedAt) ? item.addedAt : 0
    const lastActive = Number.isFinite(activityMs) ? Math.max(addedMs, activityMs) : addedMs

    projects.push({
      path: item.path,
      name: projectName(item.path),
      dailySessionCounts,
      lastActive,
      chatCount: Math.max(recentChats, activeChatCount),
      terminalCount: activeTerminalCount,
      activeCount
    })
  }

  return projects.sort((a, b) => {
    if (b.activeCount !== a.activeCount) return b.activeCount - a.activeCount
    return b.lastActive - a.lastActive
  })
}
