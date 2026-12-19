import { backend } from '$lib/api/backend'
import { MAX_FILE_BYTES } from '$lib/api/client.files'
import { getHostTransport } from '$lib/api/transport'
import { mediaMimeType } from '$lib/features/editor/languageMap'
import type { AssetHandle } from './index'

export async function loadStreamedAsset(
  projectPath: string,
  filePath: string,
  signal: AbortSignal
): Promise<AssetHandle> {
  signal.throwIfAborted()
  const stat = await backend.files.stat(projectPath, filePath)
  signal.throwIfAborted()
  if (!stat.regular) throw new Error('Not a regular file')
  if (stat.size > MAX_FILE_BYTES) throw new Error(`File exceeds the ${MAX_FILE_BYTES / (1024 * 1024)} MiB media limit`)

  const requestId = crypto.randomUUID()
  const cancel = () => void backend.files.cancelReadStream(requestId).catch(() => {})
  signal.addEventListener('abort', cancel, { once: true })
  try {
    const { readFileBytes } = getHostTransport()
    if (!readFileBytes) throw new Error('Binary file reads unavailable')
    const { bytes } = await readFileBytes({ requestId, projectPath, filePath, version: stat.version, size: stat.size })
    signal.throwIfAborted()
    const url = URL.createObjectURL(new Blob([bytes], { type: mediaMimeType(filePath) }))
    return { url, dispose: () => URL.revokeObjectURL(url) }
  } finally {
    signal.removeEventListener('abort', cancel)
  }
}
