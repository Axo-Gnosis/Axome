import { splitLocation } from '$lib/utils/location'
import { basename } from '$lib/utils/paths'

export function projectName(path: string): string {
  const folder = splitLocation(path).path
  return basename(folder.replace(/\/+$/, '')) || folder
}
