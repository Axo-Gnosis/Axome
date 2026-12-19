/**
 * The pairing form on the Machines settings page. Module state so a
 * `axome-pair:` deep link can fill it in before the page mounts. `name` is
 * null until the user picks one; the form suggests one from the link.
 */
export const pairForm = $state<{ input: string; name: string | null }>({ input: '', name: null })

export function fingerprintKey(fingerprint: string): string {
  return fingerprint.replace(/^SHA256:/i, '').toLowerCase()
}

/** Preview only. The backend validates the original link before connecting. */
export function parsePairLink(link: string) {
  try {
    const url = new URL(link)
    const join = url.search === '?join' && link.endsWith('?join')
    const parts = url.pathname.split('/')
    if (
      url.protocol !== 'axome-pair:' ||
      !url.hostname ||
      url.username ||
      url.password ||
      (link.includes('?') && !join) ||
      link.includes('#') ||
      !url.port ||
      parts.length !== 3 ||
      !/^(?:SHA256:)?[a-fA-F0-9]{64}$/i.test(parts[1]) ||
      !/^[A-Za-z0-9_-]+$/.test(parts[2])
    )
      return null
    const port = Number(url.port)
    if (port < 1 || port > 65535) return null
    const host = url.hostname.replace(/^\[|\]$/g, '')
    if (!/^[A-Za-z0-9_.:-]+$/.test(host)) return null
    return { join, host, port, fingerprint: parts[1], name: host.replace(/[^A-Za-z0-9_-]/g, '-') || 'remote' }
  } catch {
    return null
  }
}

export function pairCommand(address: string): string | null {
  try {
    const url = new URL(`https://${address}`)
    if (url.username || url.password || url.pathname !== '/' || url.search || url.hash || !url.hostname) return null
    const host = url.hostname.replace(/^\[|\]$/g, '')
    return `ssh -- '${host.replace(/'/g, "'\\''")}' axome-server pair`
  } catch {
    return null
  }
}
