import { notify } from '$lib/features/notifications/state.svelte'
import { saveAxo } from '$lib/features/settings/state/axo.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import { createAutoSaver } from './autoSaver.svelte'
import { getSettings, getSettingsHost } from '../state/settings.svelte'

/** Keep field drafts, null-on-empty values, and debounce keys consistent across axo pages. */
export function createAxoFields() {
  const host = getSettingsHost()
  const drafts = $state<Record<string, unknown>>({})
  const turns = new Map<string, number>()
  const saver = createAutoSaver()

  function save(path: string[], value: unknown, pending?: unknown) {
    const key = JSON.stringify(path)
    const turn = (turns.get(key) ?? 0) + 1
    turns.set(key, turn)
    if (pending !== undefined) drafts[key] = pending
    const patch = path.reduceRight<Record<string, unknown>>(
      (nested, part, index) => ({ [part]: index === path.length - 1 ? value : nested }),
      {}
    )
    saver.schedule(key, async () => {
      try {
        await saveAxo(patch, host)
      } catch (error) {
        notify.error('Save agent settings failed', getErrorMessage(error))
      } finally {
        if (turns.get(key) === turn) delete drafts[key]
      }
    })
  }

  function draft<T>(path: string[], saved: T): T {
    const key = JSON.stringify(path)
    return Object.hasOwn(drafts, key) ? (drafts[key] as T) : saved
  }

  function number(path: string[], input: HTMLInputElement) {
    const text = input.value
    const key = JSON.stringify(path)
    drafts[key] = text
    if (!input.validity.valid) {
      turns.set(key, (turns.get(key) ?? 0) + 1)
      return
    }
    save(path, text === '' ? null : Number(text), text)
  }

  return {
    host,
    get settings() {
      return getSettings()?.axo
    },
    draft,
    value(path: string[], saved: string | number | null): string | number {
      return draft(path, saved ?? '')
    },
    save,
    number
  }
}

export type AxoFields = ReturnType<typeof createAxoFields>
