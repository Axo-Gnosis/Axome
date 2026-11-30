const SCHEME_URL = /^([a-zA-Z][a-zA-Z0-9+.-]*):\/\/(.*)$/

/** A literal `<scheme>://…` URL: no sanitizing or special casing. */
export function isSchemeUrl(value: string): boolean {
  return SCHEME_URL.test(value)
}

export function schemeOfUrl(value: string): string | undefined {
  return value.match(SCHEME_URL)?.[1].toLowerCase()
}
