import { backend } from '$lib/api/backend'
import type { SavedProject } from '$lib/types/backend'
import { serverOf } from '$lib/utils/paths'

export { projectName } from './paths'

let savedProjects = $state<SavedProject[]>([])
const projectsByLastOpened = $derived(savedProjects.toSorted((a, b) => b.lastOpenedAt - a.lastOpenedAt))
let catalogEventRevision = 0

/** Recent is a display projection; undefined = all hosts, null = the current host. */
export function getRecentProjects(server?: string | null, exclude?: string | null): SavedProject[] {
  return projectsByLastOpened
    .filter(({ path }) => path !== exclude && (server === undefined || serverOf(path) === server))
    .slice(0, 12)
}

export function getSavedProjects(): SavedProject[] {
  return savedProjects
}

async function readCatalog(call: () => Promise<SavedProject[]>, isCurrent?: () => boolean): Promise<SavedProject[]> {
  const revision = catalogEventRevision
  const list = await call()
  // An event can carry a newer catalog than an in-flight full-list reply.
  if (catalogEventRevision === revision && (isCurrent?.() ?? true)) savedProjects = list
  return list
}

export function refreshProjects(): Promise<SavedProject[]> {
  return readCatalog(() => backend.projects.list())
}

export function initProjectsState() {
  let disposed = false
  let unsubscribe: (() => void) | undefined

  function dispose(): void {
    if (disposed) return
    disposed = true
    unsubscribe?.()
  }

  const ready = (async () => {
    try {
      const stop = await backend.projects.onChanged((next) => {
        if (disposed) return
        catalogEventRevision++
        savedProjects = next
      })
      if (disposed) {
        stop()
        return
      }
      unsubscribe = stop
      await readCatalog(
        () => backend.projects.list(),
        () => !disposed
      )
    } catch (error) {
      dispose()
      throw error
    }
  })()

  return { ready, dispose }
}

export function touchSavedProject(path: string): Promise<SavedProject[]> {
  return readCatalog(() => backend.projects.touch(path))
}

export function removeSavedProject(path: string): Promise<SavedProject[]> {
  return readCatalog(() => backend.projects.remove(path))
}
