// The links chat text implies but does not mark up: bare session URLs, code spans that name files, images.
import type { Element, ElementContent, Root } from 'hast'
import { SKIP, visit } from 'unist-util-visit'
import { SESSION_SCHEMES } from '$lib/utils/urls'

const LINKED = [...SESSION_SCHEMES, 'file'].join('|')
const CODE_URL = new RegExp(`^(?:${LINKED})://\\S+$`)
const BARE_URL = new RegExp(`\\b(?:${LINKED})://[^\\s<>"'\`]+`, 'g')
const TRAILING_PUNCTUATION = /[.,;:!?…)\]}*_`]+$/
const LOCATION = /(?::\d+(?::\d+)?(?:-\d+)?|#L\d+(?:-L?\d+)?)$/
const SEGMENT = String.raw`[\w.@+\-\[\]()]+`
const PATH = new RegExp(`^(~/|\\.{1,2}/|/)?${SEGMENT}(?:/${SEGMENT})*(/?)$`)
const EXTENSION = /\.[A-Za-z][A-Za-z0-9]{0,9}$/
const MAX_CODE_TARGET = 400

/** The link target of an inline code span that names a file or session URL, else null. */
export function codeLinkTarget(text: string): string | null {
  if (text.length > MAX_CODE_TARGET) return null
  if (CODE_URL.test(text)) return text

  const path = text.replace(LOCATION, '')
  const match = PATH.exec(path)
  if (!match || !/[A-Za-z]/.test(path)) return null
  const [, prefix, trailing] = match
  const segments = path.split('/').filter(Boolean)
  const extension = EXTENSION.test(segments.at(-1) ?? '')
  const slash = path.includes('/')

  if (path !== text) return extension || slash ? text : null
  // Without a slash or a line, a file name looks like any dotted identifier.
  if (!slash) return null
  if (prefix && prefix !== '/') return text
  if (extension || trailing) return text
  // Short extensionless paths read as prose (and/or) or routes (/api).
  return segments.length >= (prefix ? 2 : 3) ? text : null
}

/** Prose split into plain text and the bare session or file URLs inside it. */
export function splitBareUrls(text: string): Array<string | { url: string }> {
  const parts: Array<string | { url: string }> = []
  let end = 0
  for (const match of text.matchAll(BARE_URL)) {
    const url = match[0].replace(TRAILING_PUNCTUATION, '')
    // Stripping `local://.` leaves `local://` or less, which names nothing.
    if (!/:\/\/./.test(url)) continue
    if (match.index > end) parts.push(text.slice(end, match.index))
    parts.push({ url })
    end = match.index + url.length
  }
  if (end < text.length) parts.push(text.slice(end))
  return parts
}

/** Link clicks percent-decode their href; literal text must survive that. */
function literalHref(text: string): string {
  return text.replaceAll('%', '%25')
}

function link(href: string, child: ElementContent, className?: string): Element {
  return {
    type: 'element',
    tagName: 'a',
    properties: className ? { href, className: [className] } : { href },
    children: [child]
  }
}

export function collectText(nodes: ElementContent[]): string {
  let out = ''
  for (const node of nodes) {
    if (node.type === 'text') out += node.value
    else if (node.type === 'element') out += collectText(node.children)
  }
  return out
}

/** Links bare session URLs, code spans that name files, and images to the file they show. */
export function rehypeChatLinks(): (tree: Root) => void {
  return (tree) => {
    visit(tree, (node, index, parent) => {
      if (!parent || index === undefined) return
      if (node.type === 'text') {
        const parts = splitBareUrls(node.value)
        if (!parts.some((part) => typeof part !== 'string')) return
        const nodes = parts.map((part): ElementContent =>
          typeof part === 'string'
            ? { type: 'text', value: part }
            : link(literalHref(part.url), { type: 'text', value: part.url })
        )
        parent.children.splice(index, 1, ...nodes)
        return [SKIP, index + nodes.length]
      }
      if (node.type !== 'element') return
      if (node.tagName === 'a' || node.tagName === 'pre') return SKIP
      if (node.tagName === 'code') {
        const [only, ...rest] = node.children
        const target = only?.type === 'text' && rest.length === 0 ? codeLinkTarget(only.value) : null
        if (target === null) return
        parent.children[index] = link(literalHref(target), node, 'axome-code-link')
        return SKIP
      }
      if (node.tagName === 'img') {
        const src = node.properties.src
        if (typeof src !== 'string' || !src || src.startsWith('data:') || src.startsWith('//')) return
        parent.children[index] = link(src, node)
        return SKIP
      }
    })
  }
}
