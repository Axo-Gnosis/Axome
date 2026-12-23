// Whitespace-separated filter DSL tokens shared by sidebar searches. The
// query string stays the single source of truth for what's visible; filter
// menus toggle literal tokens in it instead of owning parallel state.

/** Splits on whitespace while keeping double-quoted text inside a token (e.g. path:"my repo"). */
export function splitTokens(query: string): string[] {
  const tokens: string[] = []
  let current = ''
  let quoted = false
  for (const ch of query) {
    if (ch === '"') {
      quoted = !quoted
    } else if (!quoted && /\s/.test(ch)) {
      if (current) {
        tokens.push(current)
        current = ''
      }
    } else {
      current += ch
    }
  }
  if (current) tokens.push(current)
  return tokens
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
  return next.map((t) => (/\s/.test(t) ? t.replace(/^([^:]*:)?(.*)$/, (_, p = '', v) => `${p}"${v}"`) : t)).join(' ')
}
