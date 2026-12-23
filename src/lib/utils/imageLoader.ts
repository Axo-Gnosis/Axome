// Stream-backed Markdown images for one asset root, keyed by resolved asset path or session URL.
import type { AssetHandle } from '$lib/platform'

export interface MarkdownImageLoader {
  /** Resolved asset path or session URL → object URL; shared while the key stays in use. */
  load(path: string): Promise<string | null>
  /** Drops entries whose path is not in `used`. */
  prune(used: ReadonlySet<string>): void
  dispose(): void
}

interface ImageEntry {
  controller: AbortController
  url: Promise<string | null>
  handle: AssetHandle | null
}

function disposeEntry(entry: ImageEntry): void {
  entry.controller.abort()
  entry.handle?.dispose()
  entry.handle = null
}

export function createMarkdownImageLoader(
  loadAsset: (path: string, signal: AbortSignal) => Promise<AssetHandle>
): MarkdownImageLoader {
  // Entries outlive source edits; only pruning or disposal releases them.
  const images = new Map<string, ImageEntry>()

  function start(path: string): ImageEntry {
    const controller = new AbortController()
    const entry: ImageEntry = { controller, url: Promise.resolve(null), handle: null }
    const loading = loadAsset(path, controller.signal)
    entry.url = loading.then(
      (handle) => {
        // Pruned or disposed while pending: the late result is never published.
        if (controller.signal.aborted) {
          handle.dispose()
          return null
        }
        entry.handle = handle
        return handle.url
      },
      (cause) => {
        // Failures fall back for this render only; a later render retries.
        if (images.get(path) === entry) images.delete(path)
        throw cause
      }
    )
    images.set(path, entry)
    return entry
  }

  return {
    load: (path) => (images.get(path) ?? start(path)).url,
    prune(used) {
      for (const [path, entry] of images) {
        if (used.has(path)) continue
        disposeEntry(entry)
        images.delete(path)
      }
    },
    dispose() {
      for (const entry of images.values()) disposeEntry(entry)
      images.clear()
    }
  }
}
