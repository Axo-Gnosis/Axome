import { processFile, type FileDiffMetadata } from '@pierre/diffs'
import { backend } from '$lib/api/backend'
import type { DiffFileContent, DiffSource, FileDiff } from '$lib/types/backend'

/** What a diff stack shows for one file. */
export type DiffBody =
  | { kind: 'patch'; patch: string; fileDiff: FileDiffMetadata }
  | { kind: 'contents'; oldContent: string; newContent: string }
  | { kind: 'unavailable'; reason: 'binary' | 'too_large' | 'missing' }

export interface DiffStackSource {
  /** Bodies for the whole list in as few calls as the source allows, keyed by `FileDiff.path`. */
  loadBodies(files: readonly FileDiff[]): Promise<Map<string, DiffBody>>
  /** Both full sides of one file: for expanding hidden lines and for git line actions. */
  loadContents(file: FileDiff): Promise<DiffFileContent>
}

const CONCURRENCY = 8

/** `run` over every item, a few at a time, results in input order. */
export async function mapLimit<T, R>(items: readonly T[], run: (item: T) => Promise<R>): Promise<R[]> {
  const results = new Array<R>(items.length)
  let next = 0
  await Promise.all(
    Array.from({ length: Math.min(CONCURRENCY, items.length) }, async () => {
      while (next < items.length) {
        const index = next++
        results[index] = await run(items[index])
      }
    })
  )
  return results
}

/** A fully loaded file as a body; a null side stands for an absent file. */
export function contentsBody(content: DiffFileContent): DiffBody {
  if (content.binary) return { kind: 'unavailable', reason: 'binary' }
  if (content.oldContent === null && content.newContent === null) return { kind: 'unavailable', reason: 'missing' }
  return { kind: 'contents', oldContent: content.oldContent ?? '', newContent: content.newContent ?? '' }
}

/** A git-backed source: one patch call for the tracked files, contents only where a patch cannot carry them. */
export function gitDiffSource(
  folderPath: string,
  source: DiffSource,
  scopePath: string | null = null
): DiffStackSource {
  const loadContents = (file: FileDiff) =>
    backend.git.getDiffFile(folderPath, source, file.path, file.oldPath, file.status)
  // Parsed sections of the last load: a refresh re-parses only the files whose patch text changed.
  let parsed = new Map<string, FileDiffMetadata>()
  return {
    loadContents,
    async loadBodies(files) {
      // Untracked files are in no git diff.
      const untracked = files.filter((file) => file.status === 'untracked')
      // A rename's old path must be in the pathspec too, or git reports the file as new.
      const pathspecs = scopePath ? [scopePath, ...files.flatMap((file) => (file.oldPath ? [file.oldPath] : []))] : []
      const [sections, contents] = await Promise.all([
        backend.git.getDiffPatch(folderPath, source, pathspecs),
        mapLimit(untracked, loadContents)
      ])
      const bodies = new Map<string, DiffBody>()
      const nextParsed = new Map<string, FileDiffMetadata>()
      for (const section of sections) {
        // ponytail: no cacheKey, so highlights are recomputed per reload; hash the patch text if reload highlighting shows up in profiles
        const fileDiff = parsed.get(section.patch) ?? processFile(section.patch, { isGitDiff: true })
        if (!fileDiff) continue
        nextParsed.set(section.patch, fileDiff)
        bodies.set(
          fileDiff.name,
          section.omitted
            ? { kind: 'unavailable', reason: section.omitted }
            : { kind: 'patch', patch: section.patch, fileDiff }
        )
      }
      parsed = nextParsed
      untracked.forEach((file, index) => bodies.set(file.path, contentsBody(contents[index])))
      return bodies
    }
  }
}
