import type { BrowserTab } from '$lib/features/workbench/model'
import { splitLocation } from '$lib/utils/location'
import { decodeUrlPath, isLoopbackHostWithPort, isSchemeUrl } from '$lib/utils/urls'

const LOCAL_SESSION_FILE_RE = /^(file:\/\/\/.*\/axo\/sessions\/[^/]+\/[^/]+\/local\/)(.+)$/
const HOST_WITH_PORT_RE = /^[a-zA-Z0-9.-]+:\d+(?:\/|$|[?#])/

export function isFileUrl(url: string): boolean {
  return /^file:\/\//i.test(url.trim())
}

/** Splits a `file://` URL into its parent directory path and filename (decoded, without query/hash). */
export function fileUrlToDiskLocation(url: string): { dir: string; file: string } | null {
  if (!isFileUrl(url)) return null
  try {
    const parsed = new URL(url)
    const pathname = decodeURIComponent(parsed.pathname)
    const slash = pathname.lastIndexOf('/')
    if (slash < 0 || slash === pathname.length - 1) return null
    const dir = pathname.slice(0, slash) || '/'
    const file = pathname.slice(slash + 1)
    if (!file || file === '.' || file === '..') return null
    return { dir, file }
  } catch {
    return null
  }
}

function encodePathToFileUrl(absPath: string): string {
  const qIdx = absPath.search(/[?#]/)
  const pathPart = qIdx >= 0 ? absPath.slice(0, qIdx) : absPath
  const suffix = qIdx >= 0 ? absPath.slice(qIdx) : ''
  const encoded = pathPart
    .split('/')
    .map((segment) => encodeURIComponent(segment))
    .join('/')
  return `file://${encoded.startsWith('/') ? encoded : `/${encoded}`}${suffix}`
}

/** Normalizes user-typed or tool-provided URLs and local paths into a navigable URL. */
export function normalizeBrowserUrl(raw: string | null | undefined, folderPath?: string | null): string {
  const trimmed = raw?.trim() ?? ''
  if (!trimmed || trimmed.toLowerCase() === 'about:blank') return 'about:blank'
  // Check explicit `scheme://` URLs first; bare `host:port` (like `localhost:5173`) must NOT be treated as a scheme.
  if (isSchemeUrl(trimmed)) return trimmed
  if (trimmed.startsWith('/')) return encodePathToFileUrl(trimmed)
  if (isLoopbackHostWithPort(trimmed)) {
    return `http://${trimmed}`
  }
  if (HOST_WITH_PORT_RE.test(trimmed)) {
    return `https://${trimmed}`
  }
  if (folderPath && /\.(?:html?|svg)(?:[?#].*)?$/i.test(trimmed) && !trimmed.includes(' ')) {
    const base = splitLocation(folderPath).path.replace(/\/$/, '')
    return encodePathToFileUrl(`${base}/${trimmed.replace(/^\.?\//, '')}`)
  }
  if (trimmed.includes('.') && !trimmed.includes(' ')) {
    return `https://${trimmed}`
  }
  return trimmed
}

/** Compact user-facing representation of a browser tab's URL. */
export function formatBrowserDisplayUrl(url: string, explicitDisplayUrl?: string | null): string {
  const explicit = explicitDisplayUrl?.trim()
  if (explicit) return explicit
  const trimmed = url.trim()
  if (!trimmed || trimmed === 'about:blank') return ''
  const localMatch = LOCAL_SESSION_FILE_RE.exec(trimmed)
  if (localMatch) {
    return `local://${decodeUrlPath(localMatch[2])}`
  }
  return trimmed
}

/**
 * Resolves user-submitted address bar input into a navigable URL (plus optional logical `displayUrl`),
 * preserving `local://` session file round-trips instead of persisting an unnavigable `local://` scheme.
 */
export function resolveAddressBarInput(
  raw: string,
  currentUrl: string,
  currentDisplayUrl?: string | null,
  folderPath?: string | null
): { url: string; displayUrl?: string | null } {
  const trimmed = raw.trim()
  if (!trimmed) return { url: currentUrl, displayUrl: currentDisplayUrl }

  const shown = formatBrowserDisplayUrl(currentUrl, currentDisplayUrl)
  if (shown && trimmed === shown) {
    return { url: currentUrl, displayUrl: currentDisplayUrl ?? (trimmed.startsWith('local://') ? trimmed : null) }
  }

  if (/^local:\/\//i.test(trimmed)) {
    const baseMatch = LOCAL_SESSION_FILE_RE.exec(currentUrl.trim())
    if (baseMatch) {
      const rest = trimmed.slice('local://'.length).replace(/^\/+/, '')
      const qIdx = rest.search(/[?#]/)
      const relPath = qIdx >= 0 ? rest.slice(0, qIdx) : rest
      const suffix = qIdx >= 0 ? rest.slice(qIdx) : ''
      const segments = relPath.split('/').filter((s) => s.length > 0)
      if (segments.length > 0 && segments.every((s) => s !== '.' && s !== '..')) {
        const encodedRel = segments.map((s) => encodeURIComponent(s)).join('/')
        return {
          url: `${baseMatch[1]}${encodedRel}${suffix}`,
          displayUrl: `local://${relPath}${suffix}`
        }
      }
    }
  }

  return { url: normalizeBrowserUrl(trimmed, folderPath), displayUrl: null }
}

/** Short label for the right-pane tab strip. */
export function getBrowserTabTitle(tab: Pick<BrowserTab, 'title' | 'url' | 'displayUrl'>): string {
  const title = tab.title.trim()
  if (title) return title
  const display = formatBrowserDisplayUrl(tab.url, tab.displayUrl)
  if (!display) return 'Browser'
  if (display.startsWith('local://')) {
    const file = display.slice('local://'.length)
    const slash = file.lastIndexOf('/')
    return slash >= 0 ? file.slice(slash + 1) : file
  }
  try {
    const parsed = new URL(display)
    if (parsed.protocol === 'file:') {
      const slash = parsed.pathname.lastIndexOf('/')
      return decodeUrlPath(slash >= 0 ? parsed.pathname.slice(slash + 1) : parsed.pathname) || 'Browser'
    }
    return parsed.host || display
  } catch {
    return display
  }
}
