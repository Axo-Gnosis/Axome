import { File02Icon } from '@hugeicons/core-free-icons'
import type { Command, CommandGroup } from './types'
import { getProjectFilePaths } from '$lib/features/files/projectFiles.svelte'
import { rankPaths } from '$lib/features/files/rankPaths'
import { getVisibleProjectFolder } from '$lib/features/workbench/openItems.svelte'
import { openTextFile } from '$lib/features/workbench/surfaces/text/service.svelte'
import { basename, dirname } from '$lib/utils/paths'

// Cap on how many file results to feed bits-ui at once. The palette
// renders every row, so on monorepos with 25k files an unfiltered list
// would blow the frame budget. 200 keeps the list responsive while
// still letting fuzzy queries surface plenty of matches.
const MAX_RESULTS = 200

export interface FileQuery {
  /** The path query with any trailing `:line` stripped. */
  path: string
  /** Optional 1-based line target parsed from a `:line` suffix. */
  line: number | null
}

/**
 * Parse a file-mode query of shape `path` or `path:line`. The line
 * suffix is only honored when the trailing token is purely digits;
 * paths happen to contain colons on Windows but Axome is Linux-first
 * and POSIX paths never include `:`.
 */
export function parseFileQuery(raw: string): FileQuery {
  const trimmed = raw.trim()
  const match = trimmed.match(/^(.*):(\d+)$/)
  if (!match) return { path: trimmed, line: null }
  const line = Number(match[2])
  return { path: match[1], line: Number.isFinite(line) && line > 0 ? line : null }
}

/**
 * Build the palette groups shown when `/` mode is active. Returns one
 * "Files" group with up to MAX_RESULTS entries. Selecting an entry
 * opens the file as a non-temporary text tab, jumping to the parsed
 * line if a `:line` suffix was present, or passes its path to onPick.
 */
export function getFilePaletteGroups(
  folderPath: string | null,
  rawQuery: string,
  onPick?: (path: string) => void
): CommandGroup[] {
  if (!folderPath) return []

  const paths = getProjectFilePaths(folderPath)
  if (paths.length === 0) return []

  const { path: pathQuery, line } = parseFileQuery(rawQuery)
  const ranked = rankPaths(paths, pathQuery, MAX_RESULTS)
  if (ranked.length === 0) return []

  const commands: Command[] = ranked.map(({ path }) => {
    const dir = dirname(path)
    const entry: Command = {
      id: `file:${path}`,
      label: basename(path),
      subtitle: dir || undefined,
      icon: File02Icon,
      keywords: [path],
      onSelect: onPick
        ? () => onPick(path)
        : () => {
            if (getVisibleProjectFolder() !== folderPath) return
            void openTextFile(folderPath, path, {
              temporary: false,
              reveal: line !== null ? { kind: 'position', lineNumber: line, column: 1 } : undefined
            })
          }
    }
    return entry
  })

  return [{ heading: 'Files', commands }]
}
