/** Serializes `value` safely for embedding inside an inline `<script>` tag. */
export function escapeInlineJson(value: unknown): string {
  return JSON.stringify(value)
    .replaceAll('<', '\\u003c')
    .replaceAll('\u2028', '\\u2028')
    .replaceAll('\u2029', '\\u2029')
}

function isAsciiWhitespace(code: number): boolean {
  return code === 0x20 || code === 0x09 || code === 0x0a || code === 0x0d || code === 0x0c
}

function isAsciiTagBoundary(code: number | undefined): boolean {
  return code === undefined || code === 0x3e || code === 0x2f || isAsciiWhitespace(code)
}

function skipProlog(html: string, start: number, allowDoctype: boolean): number {
  let i = start
  while (i < html.length) {
    while (i < html.length && isAsciiWhitespace(html.charCodeAt(i))) i++
    if (html.startsWith('<!--', i)) {
      const end = html.indexOf('-->', i + 4)
      if (end === -1) return html.length
      i = end + 3
      continue
    }
    if (allowDoctype && html.slice(i, i + 9).toLowerCase() === '<!doctype') {
      const end = html.indexOf('>', i + 9)
      if (end === -1) return html.length
      i = end + 1
      allowDoctype = false
      continue
    }
    break
  }
  return i
}

/** Matches an opening `<tagName ...>` at `start`, respecting quoted `>` inside attributes. */
function matchOpeningTagEnd(html: string, start: number, tagName: string): number {
  const prefix = `<${tagName}`
  if (html.slice(start, start + prefix.length).toLowerCase() !== prefix) return -1
  if (!isAsciiTagBoundary(html.charCodeAt(start + prefix.length))) return -1
  let quote: string | null = null
  for (let i = start + prefix.length; i < html.length; i++) {
    const ch = html[i]
    if (quote) {
      if (ch === quote) quote = null
    } else if (ch === '"' || ch === "'") {
      quote = ch
    } else if (ch === '>') {
      return i + 1
    }
  }
  return -1
}

/**
 * Injects `preamble` at the very start of `<head>` by walking only the HTML5 leading prolog
 * (BOM, whitespace, comments, doctype). Ignores `<head>` / `<html>` substrings inside comments
 * or script/body text.
 */
export function injectHeadPreamble(
  html: string,
  preamble: string,
  wrapFragment: (body: string, injected: string) => string = (body, injected) =>
    `<!doctype html><html><head>${injected}</head><body>${body}</body></html>`
): string {
  const start = html.startsWith('\uFEFF') ? 1 : 0
  const afterProlog = skipProlog(html, start, true)
  const htmlEnd = matchOpeningTagEnd(html, afterProlog, 'html')
  if (htmlEnd !== -1) {
    const afterHtml = skipProlog(html, htmlEnd, false)
    const headEnd = matchOpeningTagEnd(html, afterHtml, 'head')
    if (headEnd !== -1) {
      return `${html.slice(0, headEnd)}${preamble}${html.slice(headEnd)}`
    }
    return `${html.slice(0, htmlEnd)}<head>${preamble}</head>${html.slice(htmlEnd)}`
  }
  const headEnd = matchOpeningTagEnd(html, afterProlog, 'head')
  if (headEnd !== -1) {
    return `${html.slice(0, headEnd)}${preamble}${html.slice(headEnd)}`
  }
  return wrapFragment(html, preamble)
}
