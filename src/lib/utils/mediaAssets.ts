import { platform } from '$lib/platform'
import { hostOf } from '$lib/utils/location'
import { dirname } from '$lib/utils/paths'
import { decodeUrlPath, isSessionUrl, URL_SCHEME_RE } from '$lib/utils/urls'

/** Whether Markdown may load an image from `src`: a path, http(s), file, a session URL, or a data URL that holds an image. */
export function isLoadableImageSrc(src: string): boolean {
  const trimmed = src.trim()
  const compact = trimmed.replace(/[\t\n\r]/g, '')
  if (/^data:/i.test(compact)) return /^data:image\/[a-z0-9.+-]+(?:;[^,]*)?,/i.test(trimmed)
  return !URL_SCHEME_RE.test(compact) || /^(?:https?|file):/i.test(compact) || isSessionUrl(compact)
}

// Browser-relative URLs point at Vite/Tauri chrome; use the project loader
// except for explicitly absolute paths in local desktop chat.
interface ResolvedMarkdownImage {
  url: string | null
  local: boolean
}

export async function markdownImageSrc(
  href: string | null | undefined,
  folderPath?: string,
  markdownPath?: string | null,
  /** Resolved asset path or session URL → object URL. */
  loadImage?: (pathOrUrl: string) => Promise<string | null>
): Promise<ResolvedMarkdownImage> {
  const trimmed = href?.trim()
  if (!trimmed) return { url: null, local: true }
  if (isSessionUrl(trimmed)) {
    return { url: loadImage ? await loadImage(decodeUrlPath(trimmed)) : null, local: true }
  }
  if (trimmed.startsWith('//') || (URL_SCHEME_RE.test(trimmed) && !/^file:/i.test(trimmed))) {
    return { url: trimmed, local: false }
  }
  if (!folderPath) return { url: null, local: true }
  const assets = platform.assets
  const nativeUrl = !hostOf(folderPath) ? assets.url : undefined
  const nativeAssets = Boolean(nativeUrl)
  let homePath: string | undefined
  if (trimmed.startsWith('~/') && allowsHostImagePaths(folderPath, markdownPath, nativeAssets)) {
    try {
      // Keep the backend graph out of pure resolver tests.
      const { backend } = await import('$lib/api/backend')
      homePath = await backend.folders.home()
    } catch {
      return { url: null, local: true }
    }
  }

  const localPath = resolveMarkdownImagePath(trimmed, folderPath, markdownPath, nativeAssets, homePath)
  if (!localPath) return { url: null, local: true }
  if (nativeUrl) return { url: nativeUrl(localPath.startsWith('/') ? '/' : folderPath, localPath), local: true }
  return { url: loadImage ? await loadImage(localPath) : null, local: true }
}

function allowsHostImagePaths(
  folderPath: string,
  markdownPath: string | null | undefined,
  nativeAssets: boolean
): boolean {
  return nativeAssets && markdownPath == null && folderPath.startsWith('/') && !hostOf(folderPath)
}

export function resolveMarkdownImagePath(
  href: string,
  folderPath: string | undefined,
  markdownPath: string | null | undefined,
  nativeAssets: boolean,
  homePath?: string
): string | null {
  if (!folderPath || !href) return null
  const hostPaths = allowsHostImagePaths(folderPath, markdownPath, nativeAssets)

  if (/^file:/i.test(href)) {
    const path = hostPaths ? /^file:\/\/(?:localhost)?(\/[\s\S]*)$/i.exec(href)?.[1] : undefined
    return path === undefined ? null : decodeUrlPath(path)
  }
  if (href.startsWith('~/')) {
    return hostPaths && homePath?.startsWith('/') ? homePath.replace(/\/+$/, '') + decodeUrlPath(href.slice(1)) : null
  }
  if (hostPaths && href.startsWith('/')) return decodeUrlPath(href)
  return resolveMarkdownLocalPath(markdownPath ?? '', href)
}

export function resolveMarkdownLocalPath(markdownPath: string, href: string): string | null {
  const [pathPart] = href.split(/[?#]/, 1)
  if (!pathPart) return null

  const decoded = decodeUrlPath(pathPart).replaceAll('\\', '/')
  const baseParts = decoded.startsWith('/') ? [] : dirname(markdownPath).split('/').filter(Boolean)

  for (const part of decoded.split('/')) {
    if (!part || part === '.') continue
    if (part === '..') {
      if (baseParts.length === 0) return null
      baseParts.pop()
      continue
    }
    baseParts.push(part)
  }

  return baseParts.join('/')
}
