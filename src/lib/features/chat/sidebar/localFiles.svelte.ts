import { backend } from '$lib/api/backend'
import type { ChatLocalFiles } from '$lib/types/backend'
import { ResultCache, sessionKey } from './resultCache.svelte'

// Shared by Files and Plan, which both need the session's local:// listing.
const listings = new ResultCache<ChatLocalFiles>(32)

/** The last listing loaded for the chat; `undefined` until one arrives. */
export function chatLocalFiles(folderPath: string, sessionId: string): ChatLocalFiles | undefined {
  return listings.get(sessionKey(folderPath, sessionId))
}

/**
 * Loads the listing, joining a read already running for the chat. `fresh` always starts a
 * new read, for callers that must see files written after an earlier read began.
 */
export function loadChatLocalFiles(
  folderPath: string,
  sessionId: string,
  { fresh = false }: { fresh?: boolean } = {}
): Promise<ChatLocalFiles> {
  const fetch = () => backend.chat.localFiles(folderPath, sessionId)
  const key = sessionKey(folderPath, sessionId)
  return fresh ? listings.load(key, fetch) : listings.join(key, fetch)
}
