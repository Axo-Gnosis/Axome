import { backend } from '$lib/api/backend'
import { platform } from '$lib/platform'
import { hostOf, splitLocation } from '$lib/utils/location'
import { selectFolder } from './state.svelte'

/**
 * Pick a folder on the given host (system dialog when local with a native shell,
 * otherwise Axome's folder browser starting from the host's home directory).
 */
export async function pickFolder(host: string | null, isCurrent: () => boolean = () => true): Promise<string | null> {
  const localBrowser = host === null ? platform.native : null
  const path = localBrowser
    ? await localBrowser.dialogs.selectDirectory()
    : await backend.folders.home(hostOf(host)).then((home) => (isCurrent() ? selectFolder({ path: home }) : null))
  return path ? splitLocation(path).path : null
}
