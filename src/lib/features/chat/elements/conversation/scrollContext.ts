import { getContext, setContext } from 'svelte'

export interface ConversationScroll {
  isFollowing(): boolean
}

const KEY = Symbol('conversation-scroll')
const DEFAULT_SCROLL: ConversationScroll = { isFollowing: () => true }

export function setConversationScroll(scroll: ConversationScroll): ConversationScroll {
  return setContext(KEY, scroll)
}

export function getConversationScroll(): ConversationScroll {
  return getContext<ConversationScroll | undefined>(KEY) ?? DEFAULT_SCROLL
}
