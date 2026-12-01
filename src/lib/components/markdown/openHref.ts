// Opening a link from rendered Markdown: project files, URLs and file links.
import { openLink } from '$lib/features/workbench/links/openLink'
import { resolveMarkdownLocalPath, URL_SCHEME_RE } from '$lib/utils/mediaAssets'

export interface MarkdownLinkContext {
  /** Asset root the document's relative links resolve against. */
  folderPath?: string
  /** The document's path under `folderPath`. */
  filePath?: string | null
  /** Project that owns opened links; defaults to `folderPath`. */
  linkOwner?: string
  /** The document's disk path; relative links resolve against it. */
  documentPath?: string | null
  sessionId?: string | null
}

/** Opens a non-`#` link from a Markdown document. */
export function openMarkdownTarget(href: string, context: MarkdownLinkContext): void {
  const { folderPath, filePath, linkOwner, documentPath, sessionId } = context
  let target = href
  if (documentPath && !URL_SCHEME_RE.test(href) && !href.startsWith('//')) {
    // Like project documents, a query is not part of the linked file's name.
    target = href.replace(/\?[^#]*/, '')
  } else if (filePath && !URL_SCHEME_RE.test(href) && !href.startsWith('//')) {
    const hashIndex = href.indexOf('#')
    const pathPart = hashIndex !== -1 ? href.slice(0, hashIndex) : href
    const hashPart = hashIndex !== -1 ? href.slice(hashIndex) : ''
    const resolved = resolveMarkdownLocalPath(filePath, pathPart)
    if (resolved) target = `${resolved}${hashPart}`
  }
  const owner = linkOwner ?? folderPath
  void openLink(target, owner ? { folderPath: owner, sessionId, documentPath: documentPath ?? undefined } : undefined)
}
