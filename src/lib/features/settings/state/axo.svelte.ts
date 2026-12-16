import { onMount } from 'svelte'
import { backend } from '$lib/api/backend'
import type { AxoSettings, ChatModel, ChatModelRole } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { splitRemotePath } from '$lib/utils/paths'
import { saveHostSection } from './settings.svelte'

/**
 * Models a host offers, kept current while the calling component is mounted: loaded once the
 * listeners are registered, reloaded on that host's models or extensions events. Earlier models
 * stay visible during a reload; the latest request wins.
 */
export function axoModels(
  host: string | null
): Readonly<{ models: ChatModel[]; loading: boolean; error: string | null }> {
  const state = $state<{ models: ChatModel[]; loading: boolean; error: string | null }>({
    models: [],
    loading: true,
    error: null
  })
  onMount(() => {
    const server = host === null ? null : (splitRemotePath(host)?.server ?? null)
    let disposed = false
    let generation = 0

    async function refresh() {
      if (disposed) return
      const request = ++generation
      try {
        const next = await backend.axo.models(host)
        if (request !== generation) return
        state.models = next
        state.error = null
      } catch (error) {
        if (request === generation) state.error = getErrorMessage(error)
      } finally {
        if (request === generation) state.loading = false
      }
    }

    const changed = (event: { server: string | null }) => {
      if (event.server === server) void refresh()
    }
    const listeners = [backend.axo.onModelsChanged(changed), backend.axo.onExtensionsChanged(changed)]
    void Promise.allSettled(listeners).then(refresh)
    return () => {
      disposed = true
      generation++
      for (const listener of listeners)
        void listener.then(
          (stop) => stop(),
          () => {}
        )
    }
  })
  return state
}

export const BUILTIN_ROLES = ['default', 'reason', 'work', 'dash', 'conduct', 'memory'] as const

/**
 * Roles as settings define them, for pickers: built-ins first, then custom names.
 * `@default` is `defaultModel`; a leftover `modelRoles.default` is ignored.
 */
export function settingsRoles(
  modelRoles: Record<string, string> | undefined,
  defaultModel: string | null | undefined,
  extra: string[] = []
): ChatModelRole[] {
  const names = new Set([...BUILTIN_ROLES, ...Object.keys(modelRoles ?? {}), ...extra])
  return [...names].map((name) => ({
    name,
    model: (name === 'default' ? defaultModel : modelRoles?.[name]) ?? null
  }))
}

export function saveAxo(patch: Record<string, unknown>, host: string | null): Promise<AxoSettings> {
  return saveHostSection(
    host,
    (folder) => backend.settings.setAxo(patch, folder),
    (current, axo) => ({ ...current, axo })
  )
}
