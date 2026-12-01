import { backend } from '$lib/api/backend'
import type { FileBytes, FileReadRequest } from '$lib/api/transport.web.files'
import { loadStreamedAsset } from './assets'
import type { Platform } from './index'

let documentClientId: string | undefined

export function createWebPlatform(options: {
  readFileBytes: (request: FileReadRequest) => Promise<FileBytes>
}): Platform {
  return {
    clientId: (documentClientId ??= crypto.randomUUID()),
    app: { version: async () => (await backend.app.runtimeInfo()).version },
    clipboard: {
      readText: () => navigator.clipboard.readText(),
      writeText: (text) => navigator.clipboard.writeText(text)
    },
    links: {
      async openExternal(value) {
        const url = new URL(value)
        if (!['http:', 'https:', 'mailto:'].includes(url.protocol)) {
          throw new Error(`Unsupported external URL scheme: ${url.protocol}`)
        }
        window.open(url.href, '_blank', 'noopener,noreferrer')
      }
    },
    focus: {
      onChanged(handler) {
        const focus = () => handler(true)
        const blur = () => handler(false)
        window.addEventListener('focus', focus)
        window.addEventListener('blur', blur)
        return Promise.resolve(() => {
          window.removeEventListener('focus', focus)
          window.removeEventListener('blur', blur)
        })
      }
    },
    assets: {
      load(folderPath, filePath, signal) {
        return loadStreamedAsset(
          folderPath,
          filePath,
          signal,
          async (request) => (await options.readFileBytes(request)).bytes
        )
      }
    },
    native: null
  }
}
