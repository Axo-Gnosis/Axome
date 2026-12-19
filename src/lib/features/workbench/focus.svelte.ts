import { backend } from '$lib/api/backend'
import { releaseFolder } from '$lib/features/folders/lifecycle'
import { rememberSidebar } from '$lib/features/folders/sidebar'
import { notify } from '$lib/features/notifications/state.svelte'
import { touchSavedProject } from '$lib/features/projects/state.svelte'
import { saveLastActiveProject } from '$lib/features/workbench/persistence'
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
  saveLastActiveProject(folderPath)
}

async function releaseClaim(folderPath: string): Promise<void> {
  await releaseFolder(folderPath).catch((error) => console.warn('Failed to release folder:', error))
}

/** Claim before publishing focus, and finish selection before another request can replace it. */
export function setActiveProject<T>(
  path: string,
  select: (folderPath: string, changed: boolean) => T | Promise<T>,
  options?: { resolve?: boolean; when?: () => boolean; prepare?: (folderPath: string) => boolean | Promise<boolean> }
): Promise<T | null> {
  return queueFocus(async () => {
    if (options?.when && !options.when()) return null
    let folderPath: string
    const previous = activeFolderPath
    try {
      folderPath = normalizeAbsolutePath(options?.resolve ? (await backend.folders.resolve(path)).path : path)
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
      notify.error('Could not open folder', getErrorMessage(error))
      return null
    }

    const changed = folderPath !== previous
    if (options?.prepare) {
      let ready = false
      try {
        const prepared = options.prepare(folderPath)
        ready = typeof prepared === 'boolean' ? prepared : await prepared
      } finally {
        if (!ready && changed) await releaseClaim(folderPath)
      }
      if (!ready) return null
    }

    if (changed) publishFocus(folderPath)
    if (changed || options?.resolve) {
      void touchSavedProject(folderPath).catch((error) =>
        notify.warning('Folder opened; project not saved', getErrorMessage(error))
      )
    }
    try {
      return await select(folderPath, changed)
    } finally {
      if (changed && previous !== null) {
        rememberSidebar(previous)
        await releaseClaim(previous)
      }
    }
  })
}

export function clearActiveProject(when: (folderPath: string) => boolean, release = releaseClaim): Promise<void> {
  return queueFocus(async () => {
    const previous = activeFolderPath
    if (previous === null || !when(previous)) return
    publishFocus(null)
    await release(previous)
  })
}
