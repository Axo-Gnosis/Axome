function normalizeSlashes(path: string): string {
  return path.replaceAll('\\', '/')
}

interface RemotePath {
  server: string
  path: string
}

/** Split `axome://<server>/<absolute path>`; `null` for a local or malformed path. */
export function splitRemotePath(value: string): RemotePath | null {
  if (!value.startsWith('axome://')) return null
  const separator = value.indexOf('/', 'axome://'.length)
  return separator > 'axome://'.length
    ? { server: value.slice('axome://'.length, separator), path: value.slice(separator) }
    : null
}

/** The remote server of a path, or `null` for the current host. */
export function serverOf(path: string | null | undefined): string | null {
  return path ? (splitRemotePath(path)?.server ?? null) : null
}

/** Qualify a host-native path without changing its filesystem bytes. */
export function remotePath(server: string | null | undefined, path: string): string {
  return server ? `axome://${server}${path.startsWith('/') ? path : `/${path}`}` : path
}

/** Canonical `axome://<server>/` host URI for a remote path, or `null` for local. */
export function hostRoot(folderPath: string | null | undefined): string | null {
  const server = serverOf(folderPath)
  return server ? remotePath(server, '/') : null
}

function normalizeLocalAbsolutePath(path: string): string {
  const cleaned = normalizeSlashes(path).replace(/\/+/g, '/')
  if (cleaned === '/') return cleaned
  return cleaned.replace(/\/$/, '')
}

function normalizeRelativePath(path: string): string {
  const cleaned = normalizeSlashes(path)
    .replace(/^\.\/+/, '')
    .replace(/\/+/g, '/')
  return cleaned.replace(/\/$/, '')
}

export function normalizeAbsolutePath(path: string): string {
  const cleaned = normalizeSlashes(path)
  if (!cleaned.startsWith('axome://')) return normalizeLocalAbsolutePath(cleaned)
  const remote = splitRemotePath(cleaned)
  if (!remote) return normalizeLocalAbsolutePath(cleaned)
  return remotePath(remote.server, normalizeLocalAbsolutePath(remote.path))
}

export function resolveProjectFile(folderPath: string, filePath: string): string {
  return normalizeAbsolutePath(`${folderPath}/${filePath}`)
}

export function isEqualOrParent(parentPath: string, childPath: string): boolean {
  const parent = normalizeRelativePath(parentPath)
  const child = normalizeRelativePath(childPath)
  if (parent === child) return true
  if (parent === '') return child.length > 0
  return child.startsWith(`${parent}/`)
}
/** Component-boundary containment on one host; remote and local paths never overlap. */
export function isPathWithin(rootPath: string, candidatePath: string): boolean {
  // Inputs are canonical Linux paths: backslashes and newlines are filename bytes, not separators.
  const rootRemote = splitRemotePath(rootPath)
  const candidateRemote = splitRemotePath(candidatePath)
  if (rootRemote?.server !== candidateRemote?.server) return false
  const root = (rootRemote?.path ?? rootPath).replace(/\/+$/, '') || '/'
  const candidate = (candidateRemote?.path ?? candidatePath).replace(/\/+$/, '') || '/'
  return root === '/' ? candidate.startsWith('/') : candidate === root || candidate.startsWith(`${root}/`)
}

export function toProjectRelativePath(folderPath: string, absolutePath: string): string | null {
  const root = normalizeAbsolutePath(folderPath)
  const absolute = normalizeAbsolutePath(absolutePath)
  if (absolute === root) return ''
  const prefix = root.endsWith('/') ? root : `${root}/`
  if (!absolute.startsWith(prefix)) return null
  const relative = absolute.slice(prefix.length)
  return normalizeRelativePath(relative)
}

export function basename(path: string): string {
  const normalized = normalizeSlashes(path)
  const index = normalized.lastIndexOf('/')
  return index === -1 ? normalized : normalized.slice(index + 1)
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

export function dirname(path: string): string {
  const normalized = normalizeRelativePath(path)
  const index = normalized.lastIndexOf('/')
  return index === -1 ? '' : normalized.slice(0, index)
}

/** Parent folder on the same host; a filesystem root is its own parent. */
export function parentFolder(path: string): string {
  const remote = splitRemotePath(path)
  return remotePath(remote?.server, dirname(remote?.path ?? path) || '/')
}

function homePrefix(path: string): string {
  return path.match(/^\/(?:home\/[^/]+|root)(?=\/|$)/)?.[0] ?? ''
}

/** Shorten an absolute path's parent directory, replacing the home prefix with ~. */
export function parentPath(path: string): string {
  const parent = dirname(path)
  const home = homePrefix(parent)
  return home ? '~' + parent.slice(home.length) : parent
}
