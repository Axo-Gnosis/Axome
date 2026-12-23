import { backend } from '$lib/api/backend'
import { platform, type AssetHandle } from '$lib/platform'
import { diskLocation } from '$lib/features/workbench/document'
import { hostOf } from '$lib/utils/location'
import { parseNoteUrl } from '$lib/utils/urls'
import { resolveFileLocationPath } from './openLink'

async function loadResolvedAsset(targetPath: string, signal: AbortSignal): Promise<AssetHandle> {
  signal.throwIfAborted()
  const location = diskLocation(targetPath)
  return platform.assets.load(location.folderPath, location.filePath, signal)
}

/**
 * Loads the file a session URL names (`local://shot.png`, `note://<id>/<name>`); rejects when it is
 * not a file. Safe for untrusted Markdown: never accepts raw `axome://` locations.
 */
export async function loadSessionAsset(
  folderPath: string,
  sessionId: string | null | undefined,
  url: string,
  signal: AbortSignal
): Promise<AssetHandle> {
  if (/^axome:\/\//i.test(url)) throw new Error(`Refusing raw location URL: ${url}`)
  let targetPath: string
  if (/^note:\/\//i.test(url)) {
    const note = parseNoteUrl(url)
    if (!note || note.name === null) throw new Error(`Not a file: ${url}`)
    const relative = await backend.notes.resolveAttachment(folderPath, note.id, note.name)
    targetPath = await resolveFileLocationPath(relative, folderPath)
  } else {
    if (!sessionId) throw new Error(`No session resolves ${url}`)
    const target = await backend.chat.resolveLink(folderPath, sessionId, url)
    if (target.kind !== 'file' || target.isDir) throw new Error(`Not a file: ${url}`)
    targetPath = await resolveFileLocationPath(target.path, folderPath)
  }
  return loadResolvedAsset(targetPath, signal)
}

/**
 * Loads a trusted backend-produced `ChatPart` saved attachment, allowing host-qualified `axome://`
 * locations in addition to session URLs.
 */
export async function loadPartAsset(
  folderPath: string,
  sessionId: string | null | undefined,
  url: string,
  signal: AbortSignal
): Promise<AssetHandle> {
  if (hostOf(url) !== null) {
    const targetPath = await resolveFileLocationPath(url, folderPath)
    return loadResolvedAsset(targetPath, signal)
  }
  return loadSessionAsset(folderPath, sessionId, url, signal)
}
