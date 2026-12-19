/**
 * Converts a flat list of paths into a generic nested tree.
 */

export interface FileTreeNode<T extends { path: string }> {
  /** Segment name (e.g. "components" or "Foo.svelte") */
  name: string
  /** Full relative path from project root */
  path: string
  type: 'file' | 'directory'
  children: FileTreeNode<T>[]
  /** Only set on leaf file nodes */
  change?: T
  /**
   * Depth-first position in the tree, unique within it. Lets a per-query pass
   * (see `buildTreeFilter`) record a verdict per node in a flat array instead
   * of hashing paths. Assigned by `buildFileTree`; nodes built elsewhere must
   * keep it unique too.
   */
  index: number
  /** `name` lowercased once at build time, so filtering never re-lowercases. */
  lowerName: string
}

/**
 * Build a nested tree from flat paths.
 * Single-child directory chains are compacted (e.g. "src/lib" instead of "src" > "lib").
 */
export function buildFileTree<T extends { path: string }>(changes: T[]): FileTreeNode<T>[] {
  const root: FileTreeNode<T> = {
    name: '',
    path: '',
    type: 'directory',
    children: [],
    index: 0,
    lowerName: ''
  }

  // Path-keyed lookup per kind, so wide directories (thousands of changes in
  // one folder, or a whole-project listing) stay linear instead of scanning
  // siblings for every segment. A file and a directory may share a path.
  const files = new Map<string, FileTreeNode<T>>()
  const dirs = new Map<string, FileTreeNode<T>>()

  for (const change of changes) {
    const segments = change.path.split('/')
    let current = root
    let partialPath = ''

    for (let i = 0; i < segments.length; i++) {
      const segment = segments[i]
      const isFile = i === segments.length - 1
      partialPath = i === 0 ? segment : `${partialPath}/${segment}`
      const byPath = isFile ? files : dirs

      let child = byPath.get(partialPath)

      if (!child) {
        child = {
          name: segment,
          path: partialPath,
          type: isFile ? 'file' : 'directory',
          children: [],
          change: isFile ? change : undefined,
          index: 0,
          lowerName: segment.toLowerCase()
        }
        current.children.push(child)
        byPath.set(partialPath, child)
      }

      if (!isFile) {
        current = child
      }
    }
  }

  sortTree(root)
  const nodes = compactTree(root.children)
  indexTree(nodes, 0)
  return nodes
}

/** Number of nodes in a tree built by [`buildFileTree`]. */
export function treeNodeCount<T extends { path: string }>(nodes: FileTreeNode<T>[]): number {
  if (nodes.length === 0) return 0
  // Indexes are assigned depth-first, so the highest one sits at the end of
  // the last root's deepest trailing chain.
  let last = nodes[nodes.length - 1]
  while (last.children.length > 0) last = last.children[last.children.length - 1]
  return last.index + 1
}

/**
 * Path of the row that shows `path`: its own node, or the compacted directory
 * row whose merged chain swallowed it (`src` → the `src/lib` row). Null when
 * nothing at or under `path` is in the tree.
 */
export function findTreeRowPath<T extends { path: string }>(nodes: FileTreeNode<T>[], path: string): string | null {
  for (const node of nodes) {
    if (node.path === path || node.path.startsWith(path + '/')) return node.path
    if (path.startsWith(node.path + '/')) return findTreeRowPath(node.children, path)
  }
  return null
}

function indexTree<T extends { path: string }>(nodes: FileTreeNode<T>[], next: number): number {
  for (const node of nodes) {
    node.index = next
    next = indexTree(node.children, next + 1)
  }
  return next
}

// Same ordering as `localeCompare` with no arguments, without its per-call
// collator lookup.
const nameCollator = new Intl.Collator()

function sortTree(node: FileTreeNode<{ path: string }>): void {
  node.children.sort((a, b) => {
    if (a.type !== b.type) return a.type === 'directory' ? -1 : 1
    return nameCollator.compare(a.name, b.name)
  })
  for (const child of node.children) {
    if (child.type === 'directory') sortTree(child)
  }
}

/**
 * Collapse directory chains where a directory has exactly one child
 * that is also a directory. "src" > "lib" becomes "src/lib".
 *
 * Fully immutable; returns new nodes rather than mutating inputs.
 */
function compactTree<T extends { path: string }>(nodes: FileTreeNode<T>[]): FileTreeNode<T>[] {
  return nodes.map((node) => {
    if (node.type !== 'directory') return node

    const compactedChildren = compactTree(node.children)

    if (compactedChildren.length === 1 && compactedChildren[0].type === 'directory') {
      const child = compactedChildren[0]
      return {
        ...child,
        name: `${node.name}/${child.name}`,
        lowerName: `${node.lowerName}/${child.lowerName}`
      }
    }

    return { ...node, children: compactedChildren }
  })
}

/** A flat row produced by [`flattenVisibleTree`]; node + indent depth. */
export interface FlatTreeRow<T extends { path: string }> {
  node: FileTreeNode<T>
  depth: number
}

/**
 * Flatten a tree into the ordered sequence of rows that are currently
 * visible; i.e. the root nodes plus the children of any expanded
 * directory. Used to feed a virtualized renderer.
 *
 * `isCollapsed` receives the node rather than its path so callers can answer
 * from the node itself — the tree filter keeps its verdicts in an array keyed
 * by `index`, and this runs once per node.
 */
export function flattenVisibleTree<T extends { path: string }>(
  nodes: FileTreeNode<T>[],
  isCollapsed: (node: FileTreeNode<T>) => boolean
): FlatTreeRow<T>[] {
  const out: FlatTreeRow<T>[] = []
  const walk = (level: FileTreeNode<T>[], depth: number): void => {
    for (const node of level) {
      out.push({ node, depth })
      if (node.type === 'directory' && !isCollapsed(node)) {
        walk(node.children, depth + 1)
      }
    }
  }
  walk(nodes, 0)
  return out
}
