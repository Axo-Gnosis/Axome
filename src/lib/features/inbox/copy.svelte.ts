export type CopyMode = 'continue' | 'fork'
type Source = { folderPath: string; sessionId: string }

let request = $state.raw<{ source: Source; mode: CopyMode } | null>(null)

export function showCopyChatDialog({ folderPath, sessionId }: Source, mode: CopyMode): void {
  request ??= { source: { folderPath, sessionId }, mode }
}

export function getCopyRequest() {
  return request
}

export function closeCopyChatDialog(): void {
  request = null
}
