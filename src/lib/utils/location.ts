export type HostId = string

const prefix = 'axome://'

/** Location keys are not URLs: #, ?, % and backslashes are literal path bytes. */
export function locationKey(host: HostId | null, path: string): string {
  return host === null ? path : `${prefix}${host}${path.startsWith('/') ? path : `/${path}`}`
}

export function splitLocation(key: string): { host: HostId | null; path: string } {
  if (key.startsWith(prefix)) {
    const slash = key.indexOf('/', prefix.length)
    if (slash > prefix.length) return { host: key.slice(prefix.length, slash), path: key.slice(slash) }
  }
  return { host: null, path: key }
}

export function hostOf(key: string | null | undefined): HostId | null {
  return key == null ? null : splitLocation(key).host
}

/** The host-scoped key for a remote location, or null for the local service. */
export function hostRootKey(key: string | null | undefined): string | null {
  const host = hostOf(key)
  return host === null ? null : locationKey(host, '/')
}

/** Decode an external `axome://<host>/<path>` link once, before creating an opaque location key. */
export function parseWorkspaceLink(link: string): { host: string; path: string } | null {
  if (!/^axome:\/\/[A-Za-z0-9_-]+(?:\/[^?#\x00-\x20\x7f]*)?$/.test(link)) return null
  try {
    const url = new URL(link)
    const path = decodeURIComponent(url.pathname || '/')
    return path.includes('\0') ? null : { host: url.hostname, path }
  } catch {
    return null
  }
}

/**
 * Display only: an absolute path split into its folder name and what leads to it, with
 * `home` (the user's home on that machine) written as `~`.
 */
export function shortPath(path: string, home: string | null): { prefix: string; name: string } {
  const base = home?.replace(/\/+$/, '')
  const short = base && (path === base || path.startsWith(`${base}/`)) ? `~${path.slice(base.length)}` : path
  const slash = short.lastIndexOf('/')
  return slash === short.length - 1
    ? { prefix: '', name: short }
    : { prefix: short.slice(0, slash + 1), name: short.slice(slash + 1) }
}

/** Format a location key for editing; callers supply `formatHost` to prefer unique machine names. */
export function editableLocation(key: string, formatHost: (host: HostId) => string = (host) => host): string {
  const { host, path } = splitLocation(key)
  return host ? workspaceLink(formatHost(host), path) : path
}

/** The external link for an absolute path on `host`; `parseWorkspaceLink` reverses it. */
export function workspaceLink(host: string, path: string): string {
  return locationKey(host, path.split('/').map(encodeURIComponent).join('/'))
}
