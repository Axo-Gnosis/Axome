// Markdown links: opening them, and completing project paths and heading anchors as standard relative links.
import type { Completion, CompletionContext, CompletionResult } from '@codemirror/autocomplete'
import { ensureSyntaxTree, syntaxTree } from '@codemirror/language'
import type { EditorState } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import type { SyntaxNode, Tree } from '@lezer/common'
import GithubSlugger from 'github-slugger'
import { backend } from '$lib/api/backend'
import { openMarkdownTarget } from '$lib/components/markdown/openHref'
import { mediaKind } from '$lib/features/editor/languageMap'
import { ensureProjectFiles, getProjectFilePaths } from '$lib/features/files/projectFiles.svelte'
import { rankPaths } from '$lib/features/files/rankPaths'
import { resolveMarkdownLocalPath } from '$lib/utils/mediaAssets'
import { fileExtension } from '$lib/utils/paths'
import { markdownContext } from './context'
import { markdownSupport } from './language'

interface Heading {
  text: string
  slug: string
  /** Offset of the heading line in the document it came from. */
  pos: number
}

const PARSE_BUDGET_MS = 200

// ponytail: entities (`&amp;`) stay as written, so their slug can differ from the preview's. Decode them if it matters.
/** A heading's text as the preview shows it: without Markdown syntax, link targets or images. */
function headingText(heading: SyntaxNode, read: (from: number, to: number) => string): string {
  let text = ''
  let at = heading.from
  const walk = (node: SyntaxNode) => {
    for (let child = node.firstChild; child; child = child.nextSibling) {
      text += read(at, child.from)
      const hidden =
        /Mark$/.test(child.name) ||
        child.name === 'LinkTitle' ||
        child.name === 'HTMLTag' ||
        child.name === 'Image' ||
        (child.name === 'URL' && child.parent?.name === 'Link')
      if (hidden) at = child.to
      else if (child.name === 'Escape') {
        text += read(child.from + 1, child.to)
        at = child.to
      } else {
        at = child.from
        walk(child)
        text += read(at, child.to)
        at = child.to
      }
    }
  }
  walk(heading)
  return (text + read(at, heading.to)).trim()
}

/** Headings in document order, slugged like the preview (duplicates get `-1`, `-2`). */
export function collectHeadings(tree: Tree, read: (from: number, to: number) => string): Heading[] {
  const slugger = new GithubSlugger()
  const headings: Heading[] = []
  tree.iterate({
    enter: (node) => {
      if (!/^(ATX|Setext)Heading[1-6]$/.test(node.name)) return
      const text = headingText(node.node, read)
      headings.push({ text, slug: slugger.slug(text), pos: node.from })
      return false
    }
  })
  return headings
}

function documentHeadings(state: EditorState): Heading[] {
  const tree = ensureSyntaxTree(state, state.doc.length, PARSE_BUDGET_MS) ?? syntaxTree(state)
  return collectHeadings(tree, (from, to) => state.sliceDoc(from, to))
}

function decode(value: string): string {
  try {
    return decodeURIComponent(value)
  } catch {
    // Malformed percent escapes remain literal anchor text.
    return value
  }
}

/** Ctrl+click target: `#slug` jumps within the document; anything else opens like the preview does. */
export function openMarkdownHref(view: EditorView, href: string): void {
  if (href.startsWith('#')) {
    const slug = decode(href.slice(1))
    const heading = documentHeadings(view.state).find((candidate) => candidate.slug === slug)
    if (!heading) return
    view.dispatch({
      selection: { anchor: heading.pos },
      effects: EditorView.scrollIntoView(heading.pos, { y: 'start' })
    })
    view.focus()
    return
  }
  const context = view.state.facet(markdownContext)
  openMarkdownTarget(href, {
    folderPath: context.markdownFolder,
    filePath: context.markdownFile,
    linkOwner: context.folderPath,
    documentPath: context.diskPath
  })
}

const LINK_ESCAPES: Record<string, string> = { '#': '%23', '?': '%3F', '(': '%28', ')': '%29' }

function encodeSegment(segment: string): string {
  // `#`, `?` and parentheses would end the path inside a Markdown link destination.
  return encodeURI(segment).replace(/[#?()]/g, (char) => LINK_ESCAPES[char])
}

/** The link from `fromFile`'s directory to `toFile`, both project-relative with `/` separators. */
export function relativeLinkPath(fromFile: string, toFile: string): string {
  const from = fromFile.split('/').slice(0, -1)
  const to = toFile.split('/')
  let shared = 0
  while (shared < from.length && shared < to.length - 1 && from[shared] === to[shared]) shared++
  return [...from.slice(shared).map(() => '..'), ...to.slice(shared)].map(encodeSegment).join('/')
}

/** The last file whose headings were read, so typing after `#` does not reread it. */
let headingCache: { key: string; headings: Heading[] } | null = null

async function fileHeadings(folderPath: string, projectPath: string): Promise<Heading[]> {
  const key = `${folderPath}\0${projectPath}`
  if (headingCache?.key === key) return headingCache.headings
  try {
    const file = await backend.files.read(folderPath, projectPath)
    const tree = markdownSupport.language.parser.parse(file.content)
    headingCache = { key, headings: collectHeadings(tree, (from, to) => file.content.slice(from, to)) }
    return headingCache.headings
  } catch {
    return []
  }
}

const LINK_START = /(!?)\[[^\]]*\]\(([^)\s]*)$/
const MAX_FILE_OPTIONS = 50

function isImagePath(path: string): boolean {
  return mediaKind(path) === 'image' || fileExtension(path) === 'svg'
}

export async function linkCompletion(completion: CompletionContext): Promise<CompletionResult | null> {
  const { state, pos } = completion
  const line = state.doc.lineAt(pos)
  const match = LINK_START.exec(line.text.slice(0, pos - line.from))
  if (!match) return null
  const [, bang, typed] = match
  const context = state.facet(markdownContext)
  const typedFrom = pos - typed.length

  const hash = typed.indexOf('#')
  if (hash !== -1) {
    const pathPart = typed.slice(0, hash)
    let headings: Heading[]
    if (pathPart === '') {
      headings = documentHeadings(state)
    } else {
      const projectPath = context.projectFile ? resolveMarkdownLocalPath(context.projectFile, pathPart) : null
      if (!projectPath) return null
      headings = await fileHeadings(context.folderPath, projectPath)
      if (completion.aborted) return null
    }
    const options: Completion[] = headings.map((heading) => ({ label: heading.text, apply: heading.slug }))
    return { from: typedFrom + hash + 1, options, validFor: /^[\w-]*$/ }
  }

  // Outside a project there is no file list to offer.
  if (context.projectFile === null) return null
  const fromFile = context.projectFile
  await ensureProjectFiles(context.folderPath)
  if (completion.aborted) return null
  const paths = getProjectFilePaths(context.folderPath).filter(
    (path) => path !== fromFile && (!bang || isImagePath(path))
  )
  const options: Completion[] = rankPaths(paths, decode(typed), MAX_FILE_OPTIONS).map(({ path }) => ({
    label: path,
    apply: relativeLinkPath(fromFile, path)
  }))
  return { from: typedFrom, options, filter: false }
}
