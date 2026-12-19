import { locationKey, splitLocation } from './location'

function normalizePath(path: string): string {
  const cleaned = path.replace(/\/+/g, '/')
  return cleaned === '/' ? cleaned : cleaned.replace(/\/$/, '')
}

function normalizeRelativePath(path: string): string {
  return normalizePath(path.replace(/^\.\/+/, ''))
}

export function normalizeAbsolutePath(key: string): string {
  const { host, path } = splitLocation(key)
  return locationKey(host, normalizePath(path))
}

export function resolveProjectFile(folderPath: string, filePath: string): string {
  const { host, path } = splitLocation(folderPath)
  return locationKey(host, normalizePath(`${path}/${filePath}`))
}

function contains(root: string, candidate: string): boolean {
  if (root === '') return true
  return candidate === root || candidate.startsWith(root === '/' ? '/' : `${root}/`)
}

export function isEqualOrParent(parentPath: string, childPath: string): boolean {
  const parent = splitLocation(parentPath)
  const child = splitLocation(childPath)
  return parent.host === child.host && contains(normalizeRelativePath(parent.path), normalizeRelativePath(child.path))
}

/** Component-boundary containment on one host; inputs are canonical Linux paths. */
export function isPathWithin(rootPath: string, candidatePath: string): boolean {
  const root = splitLocation(rootPath)
  const candidate = splitLocation(candidatePath)
  if (root.host !== candidate.host) return false
  return contains(root.path.replace(/\/+$/, '') || '/', candidate.path.replace(/\/+$/, '') || '/')
}

export function toProjectRelativePath(folderPath: string, absolutePath: string): string | null {
  const folder = splitLocation(folderPath)
  const file = splitLocation(absolutePath)
  if (folder.host !== file.host) return null
  const root = normalizePath(folder.path)
  const absolute = normalizePath(file.path)
  if (absolute === root) return ''
  const prefix = root.endsWith('/') ? root : `${root}/`
  return absolute.startsWith(prefix) ? normalizeRelativePath(absolute.slice(prefix.length)) : null
}

export function basename(key: string): string {
  const { path } = splitLocation(key)
  return path.slice(path.lastIndexOf('/') + 1)
}

export function folderName(path: string): string {
  const folder = splitLocation(path).path
  return basename(folder.replace(/\/+$/, '')) || folder
}

/** Lower-case extension of the file name, '' without one. */
export function fileExtension(path: string): string {
  const name = basename(path)
  if (!name.includes('.')) return ''
  return (name.split('.').pop() ?? '').toLowerCase()
}

export function isMarkdownFile(path: string): boolean {
  const ext = fileExtension(path)
  return ext === 'md' || ext === 'mdx'
}

function directory(path: string): string {
  const normalized = normalizeRelativePath(path)
  const index = normalized.lastIndexOf('/')
  if (index === -1) return ''
  return normalized.slice(0, index) || '/'
}

export function dirname(key: string): string {
  const { host, path } = splitLocation(key)
  return locationKey(host, directory(path))
}

/** Parent folder on the same host; a filesystem root is its own parent. */
export function parentFolder(key: string): string {
  return dirname(key) || '/'
}

/** Shorten an absolute path's parent directory, replacing the home prefix with ~. */
export function parentPath(key: string): string {
  const { host, path } = splitLocation(key)
  const parent = directory(path).replace(/^\/(?:home\/[^/]+|root)(?=\/|$)/, '~')
  return locationKey(host, parent)
}
