import { machineName } from '$lib/features/machines/state.svelte'
import { getChatsHome } from '$lib/features/sessions/state.svelte'
import { hostOf } from '$lib/utils/location'
import { folderName } from '$lib/utils/paths'

export function locationLabel(folderPath: string): string {
  const host = hostOf(folderPath)
  const label = getChatsHome(host) === folderPath ? 'Home' : folderName(folderPath)
  return host ? `${machineName(host)} · ${label}` : label
}
