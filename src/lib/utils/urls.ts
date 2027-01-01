const SCHEME_URL = /^([a-zA-Z][a-zA-Z0-9+.-]*):\/\/(.*)$/

/** Matches any RFC 3986 URL scheme prefix (`scheme:`), including non-authority schemes like `data:` or `mailto:`. */
export const URL_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/

/** Schemes a chat session resolves: axo's built-ins and Axome's host schemes. */
export const SESSION_SCHEMES = [
  'local',
  'out',
  'artifact',
  'skill',
  'memory',
  'doc',
  'note',
  'proc',
  'agent',
  'tool',
  'axo'
]

export const NOTE_SCHEME = 'note://'
export const ARTIFACT_SCHEME = 'artifact://'

/** A `note://` reference: the note itself (`name: null`) or a file stored with it. */
export interface NoteUrl {
  id: string
  name: string | null
}

/** An `artifact://` reference: the artifact itself (`path: null`) or a cached file inside it. */
export interface ArtifactUrl {
  id: string
  path: string | null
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
 * Reads a `<scheme>://` URL (case-insensitive scheme): trailing slashes dropped, then `<id>` or
 * `<id>/<rest>`, each segment percent-decoded with malformed escapes kept literal.
 * Null when the URL does not start with `<scheme>://` or has an empty id.
 */
export function parseSchemeRef(url: string, scheme: string): { id: string; rest: string | null } | null {
  const prefix = `${scheme.toLowerCase()}://`
  if (!url.toLowerCase().startsWith(prefix)) return null
  const body = url.slice(prefix.length).replace(/\/+$/, '')
  const slash = body.indexOf('/')
  const id = decodeUrlPath(slash < 0 ? body : body.slice(0, slash))
  const rest = slash < 0 ? null : decodeUrlPath(body.slice(slash + 1))
  return id ? { id, rest } : null
}

/**
 * Reads a `note://` URL (case-insensitive scheme): trailing slashes dropped, then `<id>` or
 * `<id>/<name>`, each segment percent-decoded with malformed escapes kept literal.
 * Null when the URL does not start with `note://` or has an empty id; the backend validates the components themselves.
 */
export function parseNoteUrl(url: string): NoteUrl | null {
  const parsed = parseSchemeRef(url, 'note')
  return parsed ? { id: parsed.id, name: parsed.rest } : null
}

/**
 * Reads an `artifact://` URL (case-insensitive scheme): trailing slashes dropped, then `<id>` or
 * `<id>/<path>`, each segment percent-decoded with malformed escapes kept literal.
 * Null when the URL does not start with `artifact://` or has an empty id.
 */
export function parseArtifactUrl(url: string): ArtifactUrl | null {
  const parsed = parseSchemeRef(url, 'artifact')
  return parsed ? { id: parsed.id, path: parsed.rest } : null
}
