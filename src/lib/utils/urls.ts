const SCHEME_URL = /^([a-zA-Z][a-zA-Z0-9+.-]*):\/\/(.*)$/

/** Matches any RFC 3986 URL scheme prefix (`scheme:`), including non-authority schemes like `data:` or `mailto:`. */
export const URL_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/

/** Schemes a chat session resolves: axo's built-ins and Axome's host schemes. */
export const SESSION_SCHEMES = ['local', 'artifact', 'skill', 'memory', 'doc', 'note', 'proc', 'agent', 'tool', 'axo']

export const NOTE_SCHEME = 'note://'

/** A `note://` reference: the note itself (`name: null`) or a file stored with it. */
export interface NoteUrl {
  id: string
  name: string | null
}

/** A literal `<scheme>://…` URL: no sanitizing or special casing. */
export function isSchemeUrl(value: string): boolean {
  return SCHEME_URL.test(value)
}

export function schemeOfUrl(value: string): string | undefined {
  return value.match(SCHEME_URL)?.[1].toLowerCase()
}

/** A `<scheme>://…` URL that a chat session resolves. */
export function isSessionUrl(value: string): boolean {
  const scheme = schemeOfUrl(value.trim())
  return scheme !== undefined && SESSION_SCHEMES.includes(scheme)
}

/** True for loopback hostnames (`localhost`, `127.0.0.1`, `::1`, `[::1]`). */
export function isLoopbackHost(hostname: string): boolean {
  const host = hostname.toLowerCase()
  return host === 'localhost' || host === '127.0.0.1' || host === '::1' || host === '[::1]'
}

/** True for schemeless loopback host inputs like `localhost:5173`, `127.0.0.1/app`, or `[::1]:3000`. */
export function isLoopbackHostWithPort(raw: string): boolean {
  return /^(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:\/|$)/i.test(raw)
}

/** Percent-decodes a Markdown destination; malformed escapes stay literal. */
export function decodeUrlPath(value: string): string {
  try {
    return decodeURIComponent(value)
  } catch {
    return value
  }
}

/**
 * Reads a `note://` URL (case-insensitive scheme): trailing slashes dropped, then `<id>` or
 * `<id>/<name>`, each segment percent-decoded with malformed escapes kept literal.
 * Null when the URL does not start with `note://` or has an empty id; the backend validates the components themselves.
 */
export function parseNoteUrl(url: string): NoteUrl | null {
  if (!/^note:\/\//i.test(url)) return null
  const path = url.replace(/^note:\/\//i, '').replace(/\/+$/, '')
  const slash = path.indexOf('/')
  const id = decodeUrlPath(slash < 0 ? path : path.slice(0, slash))
  const name = slash < 0 ? null : decodeUrlPath(path.slice(slash + 1))
  return id ? { id, name } : null
}
