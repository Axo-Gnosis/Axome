import { platform } from '$lib/platform'
import type { AssetHandle } from '$lib/platform'
import type { ChatPart } from '$lib/types/backend'
import { hostOf, splitLocation } from '$lib/utils/location'
import { resolveProjectFile } from '$lib/utils/paths'
import { isSchemeUrl } from '$lib/utils/urls'
import { CONTENT_LIMIT, CONTENT_LIMIT_MESSAGE } from '$lib/features/chat/parts/parts'

function isHomeReference(path: string): boolean {
  return path === '~' || path.startsWith('~/')
}

/**
 * The file part for `path` on the session's own host: project-relative inside `folderPath`,
 * otherwise the absolute path as that host sees it. Folders end in `/`.
 */
export function fileReference(path: string, folderPath: string, folder = false): string {
  const root = folderPath.replace(/\/$/, '') + '/'
  const relative = path.startsWith(root) ? path.slice(root.length) : null
  const reference = relative && !isHomeReference(relative) ? relative : splitLocation(path).path
  return folder ? reference.replace(/\/?$/, '/') : reference
}

/** Whether `path` is on the same host as `folderPath`, so axo there can open it. */
export function onHost(path: string, folderPath: string): boolean {
  return hostOf(path) === hostOf(folderPath)
}

/** Preview a move. The caller must confirm removal of incompatible references before applying it. */
export function relocateDraftParts(
  source: readonly ChatPart[],
  oldFolder: string,
  newFolder: string
): { parts: ChatPart[]; incompatible: string[] } {
  if (oldFolder === newFolder) return { parts: [...source], incompatible: [] }

  const sameHost = onHost(oldFolder, newFolder)
  const parts: ChatPart[] = []
  const incompatible: string[] = []
  for (const part of source) {
    if (part.type === 'saved') {
      incompatible.push(part.url)
    } else if (part.type !== 'file') {
      parts.push(part)
    } else if (!sameHost || isSchemeUrl(part.path)) {
      // Includes both note://id and note://id/name, as well as session-scoped URLs.
      incompatible.push(part.path)
    } else if (part.path.startsWith('/') || isHomeReference(part.path)) {
      parts.push(part)
    } else {
      const target = resolveProjectFile(oldFolder, part.path)
      parts.push({ type: 'file', path: fileReference(target, newFolder, part.path.endsWith('/')) })
    }
  }
  return { parts, incompatible }
}

/** `name`, or `stem-2.ext`, `stem-3.ext`, … when taken: the numbering axo uses when it saves content. */
export function uniqueName(name: string, taken: string[]): string {
  const dot = name.lastIndexOf('.')
  for (let copy = 1; ; copy++) {
    const candidate =
      copy === 1 ? name : dot > 0 ? `${name.slice(0, dot)}-${copy}${name.slice(dot)}` : `${name}-${copy}`
    if (!taken.includes(candidate)) return candidate
  }
}

export function blobBase64(blob: Blob): Promise<string> {
  const { promise, resolve, reject } = Promise.withResolvers<string>()
  const reader = new FileReader()
  reader.onload = () => resolve(String(reader.result).split(',')[1])
  reader.onerror = () => reject(reader.error)
  reader.readAsDataURL(blob)
  return promise
}

/** Uses the same native/web asset boundary as the media viewer. */
export async function readAttachment(folder: string, path: string, limit: number): Promise<string> {
  const assets = platform.assets
  const abort = new AbortController()
  let loaded: AssetHandle | undefined
  try {
    loaded = await assets.load(folder, path, abort.signal)
    const response = await fetch(loaded.url, { signal: abort.signal })
    if (!response.ok || !response.body) throw new Error('Could not read dropped file.')
    const reader = response.body.getReader()
    const chunks: Uint8Array<ArrayBuffer>[] = []
    let size = 0
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      size += value.byteLength
      if (size > Math.min(limit, CONTENT_LIMIT)) throw new Error(CONTENT_LIMIT_MESSAGE)
      chunks.push(value)
    }
    return await blobBase64(new Blob(chunks))
  } finally {
    abort.abort()
    loaded?.dispose()
  }
}
