// Whitespace-separated filter DSL tokens shared by sidebar searches. The
// query string stays the single source of truth for what's visible; filter
// menus toggle literal tokens in it instead of owning parallel state.

export function splitTokens(query: string): string[] {
  return query.split(/\s+/).filter(Boolean)
}

/** A test for "every word of `query` appears in the given text", ignoring case. An empty query matches everything. */
export function wordMatcher(query: string): (...text: (string | null | undefined)[]) => boolean {
  const words = splitTokens(query.toLowerCase())
  if (!words.length) return () => true
  return (...text) => {
    const haystack = text.join(' ').toLowerCase()
    return words.every((word) => haystack.includes(word))
  }
}

export function hasToken(query: string, token: string): boolean {
  const lower = token.toLowerCase()
  return splitTokens(query).some((t) => t.toLowerCase() === lower)
}

export function toggleToken(query: string, token: string, exclusivePrefix?: string): string {
  const tokens = splitTokens(query)
  const lower = token.toLowerCase()
  const hadExact = tokens.some((t) => t.toLowerCase() === lower)
  const prefix = exclusivePrefix ? exclusivePrefix.toLowerCase() : null
  const next = tokens.filter((t) => {
    const tl = t.toLowerCase()
    if (tl === lower) return false
    if (prefix && tl.startsWith(prefix)) return false
    return true
  })
  if (!hadExact) next.push(token)
  return next.join(' ')
}
