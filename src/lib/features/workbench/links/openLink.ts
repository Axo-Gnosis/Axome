import { displayLocation, resolveLaunchPath, resolveWorkspaceLink } from '$lib/features/machines/state.svelte'
import { backend } from '$lib/api/backend'
import { notify } from '$lib/features/notifications/state.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf, locationKey } from '$lib/utils/location'
import { isPathWithin, toProjectRelativePath } from '$lib/utils/paths'
import { revealPath } from '$lib/features/files/explorer.svelte'
import { openFolder, openInFolder } from '$lib/features/workbench/state.svelte'
import { openDiskFile, openTextFile, type TextRevealTarget } from '$lib/features/workbench/surfaces/text/service.svelte'
import { openNewBrowserTab } from '$lib/features/workbench/surfaces/browser/service.svelte'
import { platform } from '$lib/platform'
import { isLocalhostUrl, parseFilePathAndLocation, parseLinkTarget, type ParsedLinkTarget } from './parseLink'
import { decodeUrlPath, isSchemeUrl, NOTE_SCHEME, parseArtifactUrl, parseNoteUrl } from '$lib/utils/urls'
import { resolveMarkdownLocalPath } from '$lib/utils/mediaAssets'
import { revealNote } from '$lib/features/notes/navigation.svelte'
import { openSharedArtifact } from '$lib/features/sharing/actions'
import { diskLocation } from '$lib/features/workbench/document'

/**
 * `note://<id>` shows the note in the Notes sidebar; `note://<id>/<name>` opens a file stored with it.
 * Note links never reach the external opener: one without a folder or a valid shape is an error.
 */
async function openNoteLink(url: string, folderPath: string | undefined, reveal?: TextRevealTarget): Promise<boolean> {
  const note = parseNoteUrl(url)
  if (!folderPath || !note) throw new Error(`Cannot open ${url} outside its folder`)
  return (
    (await openInFolder(folderPath, async (folder) => {
      if (note.name === null) {
        revealNote(folder, note.id)
      } else {
        const path = await backend.notes.resolveAttachment(folder, note.id, note.name)
        await openTextFile(folder, path, { temporary: false, reveal })
      }
      return true
    })) === true
  )
}
const GITHUB_REMOTE_REGEX = /(?:github\.com[:/])([^/\s]+)\/([^/\s]+?)(?:\.git)?(?:\s|$)/
const MAX_GIT_CACHE_ENTRIES = 16
const gitRepoCache = new Map<string, { owner: string; repo: string } | null>()

async function getGitHubRepo(folderPath: string): Promise<{ owner: string; repo: string } | null> {
  if (gitRepoCache.has(folderPath)) {
    return gitRepoCache.get(folderPath) ?? null
  }

  try {
    const { content } = await backend.files.read(folderPath, '.git/config')
    const match = content.match(GITHUB_REMOTE_REGEX)
    const result = match ? { owner: match[1], repo: match[2] } : null
    if (gitRepoCache.size >= MAX_GIT_CACHE_ENTRIES) gitRepoCache.clear()
    gitRepoCache.set(folderPath, result)
    return result
  } catch {
    // Not a git repo or unable to read .git/config
    if (gitRepoCache.size >= MAX_GIT_CACHE_ENTRIES) gitRepoCache.clear()
    gitRepoCache.set(folderPath, null)
    return null
  }
}

export interface LinkOwner {
  folderPath: string
  sessionId?: string | null
  /** Resolve relative references from this document, without changing pane ownership. */
  documentPath?: string
}

export interface MarkdownLinkContext {
  /** Project that owns opened links; relative links resolve against it when `documentPath` is absent. */
  folderPath?: string
  /** The document's path under `folderPath`. */
  filePath?: string | null
  /** The document's disk path; relative links resolve against it. */
  documentPath?: string | null
  sessionId?: string | null
}

/** Opens a non-`#` link from a Markdown document. */
export function openMarkdownTarget(href: string, context: MarkdownLinkContext): void {
  const { folderPath, filePath, documentPath, sessionId } = context
  let target = href
  let encoded = true
  // Exclude scheme URLs (`issue://`, `pr://`, `mailto:`, `tel:`) and protocol-relative URLs,
  // while letting `Cargo.toml:12` resolve as a relative file link.
  const isRelative = !isSchemeUrl(href) && !/^(?:mailto|tel):/i.test(href) && !href.startsWith('//')
  if (documentPath && isRelative) {
    // Like project documents, a query is not part of the linked file's name.
    target = href.replace(/\?[^#]*/, '')
  } else if (filePath && isRelative) {
    const hashIndex = href.indexOf('#')
    const pathPart = hashIndex !== -1 ? href.slice(0, hashIndex) : href
    const hashPart = hashIndex !== -1 ? href.slice(hashIndex) : ''
    const resolved = resolveMarkdownLocalPath(filePath, pathPart)
    if (resolved) {
      target = `${resolved}${hashPart}`
      // Resolving already decoded the path; a second pass would corrupt a literal `%`.
      encoded = false
    }
  }
  void openLink(target, folderPath ? { folderPath, sessionId, documentPath: documentPath ?? undefined } : undefined, {
    encoded
  })
}

export type LinkOpenResult = { handled: true; opened: boolean } | { handled: false; opened: false }

/** A handled link may have failed to open, or have no separate destination. */
export async function openLink(
  rawTarget: string,
  owner?: LinkOwner | null,
  /** `encoded`: a Markdown destination, percent-decoded after its location is parsed. */
  options: { encoded?: boolean } = {}
): Promise<LinkOpenResult> {
  const folderPath = owner?.folderPath
  const decode = (path: string) => (options.encoded ? decodeUrlPath(path) : path)
  try {
    const target = parseLinkTarget(rawTarget)
    if (target.kind === 'uri' && target.scheme === 'note') {
      return { handled: true, opened: await openNoteLink(target.url ?? rawTarget, folderPath) }
    }
    if (target.kind === 'uri' && target.scheme === 'artifact') {
      const parsed = parseArtifactUrl(target.url ?? rawTarget)
      if (!parsed) throw new Error(`Cannot open ${rawTarget}`)
      if (parsed.path === null) {
        openSharedArtifact(parsed.id, undefined, owner ? hostOf(owner.folderPath) : null)
        return { handled: true, opened: true }
      }
      if (!owner?.sessionId) {
        throw new Error(`No active session to open ${rawTarget}`)
      }
    }
    const scheme = target.scheme
    if (owner?.sessionId && scheme && !['http', 'https', 'file', 'axome', 'issue', 'pr'].includes(scheme)) {
      const location = parseFilePathAndLocation(target.url ?? rawTarget)
      const resolved = await backend.chat.resolveLink(owner.folderPath, owner.sessionId, decode(location.filePath))
      if (resolved.kind === 'file') {
        const opened = resolved.isDir
          ? (await openFolder(await resolveFileLocationPath(resolved.path, folderPath))) !== null
          : await openFileLocation(resolved.path, location.reveal, folderPath, folderPath, {
              readOnly: resolved.readOnly
            })
        return { handled: true, opened }
      }
      if (resolved.kind === 'virtual') {
        notify.info(rawTarget, resolved.text)
        return { handled: true, opened: true }
      }
      if (scheme === 'artifact') {
        throw new Error(`Could not resolve ${rawTarget}`)
      }
    }
    if (target.kind === 'anchor') {
      // Fragment-only link (#section); handled within document or no-op.
      return { handled: true, opened: false }
    }

    if (target.kind === 'web' && target.url) {
      if (folderPath && isLocalhostUrl(target.url)) {
        openNewBrowserTab(folderPath, target.url, { reuseUrl: true })
        return { handled: true, opened: true }
      }
      await platform.links.openExternal(target.url)
      return { handled: true, opened: true }
    }

    if (target.kind === 'uri') {
      return { handled: true, opened: await handleUriLink(target, folderPath, owner?.documentPath) }
    }

    if (target.kind === 'file') {
      const path = target.path ?? rawTarget
      const documentFolder = owner?.documentPath && diskLocation(owner.documentPath).folderPath
      // Parse the link's location before decoding its path, so %23 and %3A are literal bytes.
      const literal = decode(path)
      return { handled: true, opened: await openFileLocation(literal, target.reveal, folderPath, documentFolder) }
    }
  } catch (error) {
    notify.error('Failed to open link', getErrorMessage(error))
    return { handled: true, opened: false }
  }

  return { handled: false, opened: false }
}

/** Opens a tool- or panel-supplied path for a session: scheme URLs through openLink, anything else as a file. */
export async function openOwnedPath(path: string, line: number | undefined, owner: LinkOwner): Promise<void> {
  if (path.startsWith(NOTE_SCHEME)) {
    // A note's filename is literal: the line travels beside it, never inside it.
    const reveal = line === undefined ? undefined : ({ kind: 'position', lineNumber: line, column: 1 } as const)
    await openNoteLink(path, owner.folderPath, reveal).catch((error) =>
      notify.error('Failed to open link', getErrorMessage(error))
    )
  } else if (isSchemeUrl(path)) {
    const hasLocation = parseFilePathAndLocation(path).reveal !== null
    await openLink(line === undefined || hasLocation ? path : `${path}:${line}`, owner)
  } else {
    await openFileLocation(
      path,
      line === undefined ? undefined : { kind: 'position', lineNumber: line, column: 1 },
      owner.folderPath
    )
  }
}

async function handleUriLink(
  target: ParsedLinkTarget,
  folderPath?: string | null,
  documentPath?: string
): Promise<boolean> {
  const scheme = target.scheme
  const fullUrl = target.url ?? target.raw

  if (scheme === 'file') {
    return handleFileScheme(fullUrl, folderPath, documentPath && diskLocation(documentPath).folderPath)
  }

  if (scheme === 'axome') {
    const { filePath, reveal } = parseFilePathAndLocation(fullUrl)
    return openFileLocation(await resolveWorkspaceLink(filePath), reveal, folderPath)
  }

  if (scheme === 'issue' || scheme === 'pr') {
    return handleIssueOrPrScheme(scheme, fullUrl, folderPath)
  }

  // Fallback: try opening with system opener
  try {
    await platform.links.openExternal(fullUrl)
    return true
  } catch {
    notify.error('Unsupported link', `Scheme "${scheme}://" is not supported.`)
    return false
  }
}

async function handleFileScheme(
  fullUrl: string,
  folderPath?: string | null,
  documentFolder?: string
): Promise<boolean> {
  let parsedUrl: URL
  try {
    parsedUrl = new URL(fullUrl)
  } catch {
    const rawPath = fullUrl.replace(/^file:\/\//, '')
    return openFileLocation(rawPath, null, folderPath)
  }

  const location = parsedUrl.hash
    ? { filePath: parsedUrl.pathname, reveal: parseFilePathAndLocation(`dummy${parsedUrl.hash}`).reveal }
    : parseFilePathAndLocation(parsedUrl.pathname)
  return openFileLocation(decodeUrlPath(location.filePath), location.reveal, folderPath, documentFolder)
}

async function handleIssueOrPrScheme(
  scheme: 'issue' | 'pr',
  fullUrl: string,
  folderPath?: string | null
): Promise<boolean> {
  const match = fullUrl.match(/^(?:issue|pr):\/\/(?:([^/]+)\/([^/]+)\/)?(\d+)/)
  if (!match) {
    notify.error('Invalid link', `Cannot parse ${fullUrl}`)
    return false
  }

  let owner = match[1]
  let repo = match[2]
  const id = match[3]
  const section = scheme === 'issue' ? 'issues' : 'pull'

  if (!owner || !repo) {
    if (folderPath) {
      const git = await getGitHubRepo(folderPath)
      if (git) {
        owner = git.owner
        repo = git.repo
      }
    }
  }

  if (!owner || !repo) {
    notify.error('Cannot open link', `No repository identified for ${scheme} #${id}`)
    return false
  }

  const githubUrl = `https://github.com/${owner}/${repo}/${section}/${id}`
  await platform.links.openExternal(githubUrl)
  return true
}

/** Resolve a literal filesystem path on the active folder's host, without URL or location parsing. */
export async function resolveFileLocationPath(filePath: string, folderPath?: string | null): Promise<string> {
  if (hostOf(filePath) !== null) return resolveLaunchPath(filePath)
  const host = hostOf(folderPath)
  if (filePath === '~' || filePath.startsWith('~/')) {
    const home = await backend.folders.home(host)
    return `${home}${filePath.slice(1)}`
  }
  if (filePath.startsWith('/')) return locationKey(host, filePath)
  if (!folderPath) throw new Error(`No active folder to resolve relative path "${filePath}"`)
  // Leave .. and symlinks to the filesystem; lexical normalization changes their meaning.
  return `${folderPath.replace(/\/+$/, '')}/${filePath}`
}

/** Open a literal path; unlike openLink, # and : are always filename bytes here. */
export async function openFileLocation(
  filePath: string,
  reveal?: TextRevealTarget | null,
  folderPath?: string | null,
  resolveFrom = folderPath,
  options: { readOnly?: boolean } = {}
): Promise<boolean> {
  try {
    const targetPath = await resolveFileLocationPath(filePath, resolveFrom)
    const directory = await backend.folders.resolve(targetPath).catch(() => null)
    if (directory) {
      if (folderPath && isPathWithin(folderPath, directory.path)) {
        const relative = toProjectRelativePath(folderPath, directory.path)
        if (relative) {
          return (await openInFolder(folderPath, (folder) => revealPath(folder, relative))) !== null
        }
      }
      return (await openFolder(directory.path)) !== null
    }

    // Canonicalize the parent, not the filename: preserve .. through symlink parents
    // and keep filenames containing URL fragments or line-like suffixes untouched.
    const entry = diskLocation(targetPath)
    if (!entry.filePath) throw new Error(`Cannot resolve file "${displayLocation(filePath)}"`)
    const parent = await backend.folders.resolve(entry.folderPath)
    const absolutePath = `${parent.path.replace(/\/$/, '')}/${entry.filePath}`
    const stat = await backend.files.stat(parent.path, entry.filePath)
    if (!stat.regular) throw new Error(`Not a regular file: "${displayLocation(filePath)}"`)
    if (folderPath) {
      await openDiskFile(folderPath, absolutePath, { temporary: false, reveal, readOnly: options.readOnly })
      return true
    }
    return (
      (await openInFolder(parent.path, (owner) =>
        openDiskFile(owner, absolutePath, { temporary: false, reveal, readOnly: options.readOnly })
      )) !== null
    )
  } catch (error) {
    notify.error('Cannot open file', getErrorMessage(error))
    return false
  }
}
