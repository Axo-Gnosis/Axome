import { basename, splitRemotePath } from '$lib/utils/paths'

export function projectName(path: string): string {
  const folder = splitRemotePath(path)?.path ?? path
  return basename(folder.replace(/\/+$/, '')) || folder
}
