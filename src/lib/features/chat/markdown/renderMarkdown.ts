import type { Element, ElementContent, Root } from 'hast'
import { unified } from 'unified'
import remarkParse from 'remark-parse'
import remarkGfm from 'remark-gfm'
import { remarkAlert } from 'remark-github-blockquote-alert'
import remarkRehype from 'remark-rehype'
import rehypeRaw from 'rehype-raw'
import rehypeSlug from 'rehype-slug'
import rehypeSanitize, { defaultSchema, type Options } from 'rehype-sanitize'
import rehypeStringify from 'rehype-stringify'
import { SKIP, visit } from 'unist-util-visit'
import { isLoadableImageSrc, markdownImageSrc } from '$lib/utils/mediaAssets'
import { SESSION_SCHEMES, URL_SCHEME_RE } from '$lib/utils/urls'
import { rehypeChatLinks } from './chatLinks'
import { normalizeNestedMarkdownFences } from './markdownBlocks'

export interface MarkdownCodeBlock {
  lang: string
  code: string
}

export type MarkdownImage = Promise<{ url: string | null; local: boolean }>

const UNAVAILABLE = { url: null, local: true }
const BARE_FILE_LOCATION = /^[^/?#:]+\.[^/?#:]+:\d+(?::\d+)?(?:-\d+)?$/

function normalizeDestination(value: string, link: boolean): string {
  const trimmed = value.trim()
  // `name.ext:12` reads as a protocol to the sanitizer; anchor it as a path.
  if (link && BARE_FILE_LOCATION.test(trimmed)) return `./${trimmed}`
  // The sanitizer compares protocol names case-sensitively.
  return trimmed.replace(URL_SCHEME_RE, (scheme) => scheme.toLowerCase())
}

function collectText(nodes: ElementContent[]): string {
  let out = ''
  for (const node of nodes) {
    if (node.type === 'text') out += node.value
    else if (node.type === 'element') out += collectText(node.children)
  }
  return out
}

function codeLanguage(pre: Element): { lang: string; fromCodeElement: boolean } {
  const first = pre.children[0]
  if (first?.type !== 'element' || first.tagName !== 'code') {
    return { lang: '', fromCodeElement: false }
  }
  const classes = Array.isArray(first.properties.className) ? first.properties.className : []
  for (const name of classes) {
    const value = String(name)
    if (value.startsWith('language-')) return { lang: value.slice('language-'.length), fromCodeElement: true }
  }
  return { lang: '', fromCodeElement: true }
}

const markdownSchema: Options = {
  ...defaultSchema,
  tagNames: [...(defaultSchema.tagNames ?? []), 'svg', 'path'],
  attributes: {
    ...defaultSchema.attributes,
    div: [...(defaultSchema.attributes?.div ?? []), ['className', /^markdown-alert(?:-\w+)?$/]],
    p: [['className', 'markdown-alert-title']],
    svg: [['className', 'octicon'], 'viewBox', 'width', 'height', 'ariaHidden'],
    path: ['d']
  },
  protocols: {
    ...defaultSchema.protocols,
    // App links are dispatched through openLink, never browser navigation.
    href: ['http', 'https', 'mailto', 'tel', 'file', 'axome', 'issue', 'pr', ...SESSION_SCHEMES],
    // Embedded images are MIME-checked after sanitization; data links stay blocked.
    src: [...(defaultSchema.protocols?.src ?? []), 'data', 'file', ...SESSION_SCHEMES]
  }
}

export async function renderMarkdown(
  source: string,
  folderPath?: string,
  /** Resolved asset path or session URL → object URL. */
  loadImage?: (pathOrUrl: string) => Promise<string | null>
): Promise<{ html: string; images: MarkdownImage[]; codeBlocks: MarkdownCodeBlock[] }> {
  const images: MarkdownImage[] = []
  const codeBlocks: MarkdownCodeBlock[] = []
  const processor = unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(remarkAlert)
    // Sanitize owns the single user-content- prefix, including footnote IDs.
    .use(remarkRehype, { allowDangerousHtml: true, clobberPrefix: '' })
    .use(rehypeRaw)
    .use(rehypeSlug)
    .use(() => (tree: Root) => {
      visit(tree, 'element', ({ tagName, properties }) => {
        if (tagName === 'a' && typeof properties.href === 'string') {
          properties.href = normalizeDestination(properties.href, true)
        } else if (tagName === 'img' && typeof properties.src === 'string') {
          properties.src = normalizeDestination(properties.src, false)
        }
      })
    })
    // Sanitize raw HTML and generated IDs before trusted asset/code-slot transforms.
    .use(rehypeSanitize, markdownSchema)
    .use(rehypeChatLinks)
    .use(() => (tree: Root) => {
      visit(tree, 'element', (node, index, parent) => {
        if (node.tagName === 'img') {
          // Trusted URLs are applied after publication; image I/O must not block the document.
          // A rejected or missing source takes a slot too, so it shows the unavailable text.
          const src = typeof node.properties.src === 'string' ? node.properties.src.trim() : ''
          node.properties.dataAxomeImage = String(images.length)
          node.properties.ariaBusy = 'true'
          delete node.properties.src
          images.push(
            src && isLoadableImageSrc(src)
              ? markdownImageSrc(src, folderPath, undefined, loadImage).catch(() => UNAVAILABLE)
              : Promise.resolve(UNAVAILABLE)
          )
          return
        }
        if (node.tagName === 'pre' && parent && index !== undefined) {
          const { lang, fromCodeElement } = codeLanguage(node)
          const raw = collectText(node.children)
          const code = fromCodeElement ? raw.replace(/\n$/, '') : raw
          const slotIndex = codeBlocks.length
          codeBlocks.push({ lang, code })
          parent.children[index] = {
            type: 'element',
            tagName: 'div',
            properties: {
              className: ['axome-code-slot'],
              dataAxomeCode: String(slotIndex)
            },
            children: []
          }
          return [SKIP, index + 1]
        }
      })
    })
    .use(rehypeStringify)

  return { html: String(await processor.process(normalizeNestedMarkdownFences(source))), images, codeBlocks }
}
