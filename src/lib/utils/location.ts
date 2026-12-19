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
