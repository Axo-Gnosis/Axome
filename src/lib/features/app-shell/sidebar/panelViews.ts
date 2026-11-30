import type { ChatPanelView } from '$lib/features/chat/sidebar/panels'

export type ProjectPanelView = 'files' | 'git' | 'notes'
const CHAT_PANEL_PREFIX = 'chat:'
type ChatRightPanelView = `${typeof CHAT_PANEL_PREFIX}${ChatPanelView}`
export type RightPanelView = ProjectPanelView | ChatRightPanelView

export function isChatRightPanelView(view: RightPanelView): view is ChatRightPanelView {
  return view.startsWith(CHAT_PANEL_PREFIX)
}

export function toChatPanelView(view: RightPanelView): ChatPanelView | null {
  return isChatRightPanelView(view) ? (view.slice(CHAT_PANEL_PREFIX.length) as ChatPanelView) : null
}

export function toRightPanelView(view: ChatPanelView): ChatRightPanelView {
  return `${CHAT_PANEL_PREFIX}${view}`
}
