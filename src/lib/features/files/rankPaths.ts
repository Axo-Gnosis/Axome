export interface ScoredPath {
  path: string
  score: number
}

/**
 * Rank a path against a query. Higher is better. `null` means no match.
 *
 * Tiered to mirror VSCode Quick Open intuitions:
 *  1. exact basename match           (best)
 *  2. basename startsWith(query)
 *  3. basename contains(query)
 *  4. path contains(query)
 *  5. subsequence fallback           (loosest)
 *
 * Within a tier shorter matches win — typing "foo" should rank
 * `foo.ts` above `subdir/foobarbaz.ts`.
 */
function scorePath(path: string, query: string): number | null {
  if (query.length === 0) return 0
  // Directory paths end in `/`; rank them by their own name.
  const pl = path.toLowerCase().replace(/\/$/, '')
  const ql = query.toLowerCase()
  const slash = pl.lastIndexOf('/')
  const base = slash >= 0 ? pl.slice(slash + 1) : pl

  if (base === ql) return 1_000_000
  if (base.startsWith(ql)) return 900_000 - base.length
  if (base.includes(ql)) return 800_000 - base.length
  if (pl.includes(ql)) return 700_000 - pl.length

  // Skip the subsequence fallback for very short queries: a single
  // character is a subsequence of nearly every path, so the fallback
  // would score ~25k paths on the first keystroke.
  if (ql.length < 2) return null

  let i = 0
  for (let j = 0; j < pl.length && i < ql.length; j++) {
    if (pl[j] === ql[i]) i++
  }
  if (i === ql.length) return 500_000 - pl.length
  return null
}

export function rankPaths(paths: string[], query: string, limit: number): ScoredPath[] {
  if (query.length === 0) {
    // No query: surface the first N paths in their natural (sorted)
    // order so an empty query shows something rather than blank.
    return paths.slice(0, limit).map((path) => ({ path, score: 0 }))
  }
  const scored: ScoredPath[] = []
  for (const path of paths) {
    const score = scorePath(path, query)
    if (score !== null) scored.push({ path, score })
  }
  scored.sort((a, b) => b.score - a.score || a.path.localeCompare(b.path))
  return scored.slice(0, limit)
}
