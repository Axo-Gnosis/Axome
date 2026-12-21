import { backend } from '$lib/api/backend'
import { releaseFolder } from '$lib/features/folders/lifecycle'
import { rememberSidebar } from '$lib/features/folders/sidebar'
import { notify } from '$lib/features/notifications/state.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import { normalizeAbsolutePath } from '$lib/utils/paths'
import { commitActivation } from './activation.svelte'

let activeFolderPath = $state<string | null>(null)
let focusQueue = Promise.resolve()

export function getActiveFolderPath(): string | null {
  return activeFolderPath
}

function queueFocus<T>(run: () => Promise<T>): Promise<T> {
  const result = focusQueue.then(run)
  focusQueue = result.then(
    () => {},
    () => {}
  )
  return result
}

function publishFocus(folderPath: string | null): void {
  const previous = activeFolderPath
  activeFolderPath = folderPath
  commitActivation(previous, folderPath)
}

async function releaseClaim(folderPath: string): Promise<void> {
  await releaseFolder(folderPath).catch((error) => console.warn('Failed to release folder:', error))
}

export interface FocusOptions {
  resolve?: boolean
  /** Checked on the queue and after awaits, up to the synchronous focus commit. */
  when?: () => boolean
  errorTitle?: string
  /** Report a failed resolve or claim instead of the generic toast; return false to fall back to it. */
  onError?: (error: unknown) => boolean
  /** Select anyway, with no folder focused, when the claim failed for this reason (a chat whose folder is gone). */
  unclaimed?: (error: unknown) => boolean
}

/** Claim before publishing focus, and finish selection before another request can replace it. */
export function focusFolder<T>(
  path: string,
  select: (folderPath: string, changed: boolean) => T | Promise<T>,
  options?: FocusOptions & {
    /** Return a synchronous commit (false cancels) or null to abandon the claim. */
    prepare?: (folderPath: string) => Promise<(() => boolean) | null>
  }
): Promise<T | null> {
  return queueFocus(async () => {
    const current = options?.when ?? (() => true)
    if (!current()) return null
    let folderPath: string
    const previous = activeFolderPath
    try {
      folderPath = normalizeAbsolutePath(options?.resolve ? (await backend.folders.resolve(path)).path : path)
      if (!current()) return null
      if (folderPath !== previous) {
        try {
          await backend.folders.claim(folderPath)
        } catch (error) {
          // The transport may have recorded reconnect intent before the host refused the claim.
          await backend.folders
            .release(folderPath)
            .catch((cause) => console.warn('Failed to clear rejected claim:', cause))
          throw error
        }
      }
    } catch (error) {
      if (!current()) return null
      if (options?.unclaimed?.(error)) {
        if (previous !== null) publishFocus(null)
        try {
          return await select(normalizeAbsolutePath(path), previous !== null)
        } finally {
          if (previous !== null) {
            rememberSidebar(previous)
            await releaseClaim(previous)
          }
        }
      }
      if (options?.onError?.(error)) return null
      notify.error(options?.errorTitle ?? 'Could not open folder', getErrorMessage(error))
      return null
    }

    const changed = folderPath !== previous
    let committed = false
    try {
      if (!current()) return null
      if (options?.prepare) {
        const commit = await options.prepare(folderPath)
        if (!commit || !current() || !commit()) return null
      }
      if (changed) publishFocus(folderPath)
      committed = true
      return await select(folderPath, changed)
    } finally {
      if (changed && !committed) await releaseClaim(folderPath)
      else if (changed && previous !== null) {
        rememberSidebar(previous)
        await releaseClaim(previous)
      }
    }
  })
}

export function clearFolderFocus(when: (folderPath: string) => boolean, release = releaseClaim): Promise<void> {
  return queueFocus(async () => {
    const previous = activeFolderPath
    if (previous === null || !when(previous)) return
    publishFocus(null)
    await release(previous)
  })
}
