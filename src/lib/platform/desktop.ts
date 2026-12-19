import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { getVersion } from '@tauri-apps/api/app'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { readText, writeText } from '@tauri-apps/plugin-clipboard-manager'
import { save } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import { splitRemotePath } from '$lib/utils/paths'
import { loadStreamedAsset } from './assets'
import type {
  OpenTarget,
  RunStatusEvent,
  RemoteSettings,
  RemoteStatus,
  RemoteStatusEvent,
  SettingsFileResult,
  ShortcutsFileResult
} from '$lib/types/backend'
import type { NativePlatform, OsDropEvent, Platform } from './index'

function onEvent<T>(name: string, handler: (payload: T) => void): Promise<() => void> {
  return listen<T>(name, ({ payload }) => handler(payload))
}

function onWindowEvent<T>(name: string, handler: (payload: T) => void): Promise<() => void> {
  return getCurrentWindow().listen<T>(name, ({ payload }) => handler(payload))
}

const native: NativePlatform = {
  service: {
    status: () => invoke('local_service_status'),
    onStatus: (handler) => onEvent('local-service-status', handler),
    retry: () => invoke('local_service_retry'),
    restart: () => invoke('local_service_restart'),
    stop: () => invoke('local_service_stop')
  },
  window: {
    create: () => invoke<string>('window_create'),
    ready: () => invoke<void>('window_ready'),
    setOpenFolders: (folders) => invoke<void>('window_set_open_folders', { folders }),
    openTargetFinished: (target) => invoke<void>('window_open_target_finished', { target }),
    onCloseRequested: (handler) => getCurrentWindow().onCloseRequested(handler),
    onOpenTarget: (handler) => onWindowEvent<OpenTarget>('open-target', handler),
    setDecorations: (enabled) => getCurrentWindow().setDecorations(enabled)
  },
  dialogs: {
    selectDirectory: () => invoke<string | null>('folder_select_directory'),
    saveAs: (options) => save(options)
  },
  files: {
    reveal: (path) => invoke<void>('file_reveal', { path }),
    openInTerminal: (path) => invoke<void>('folder_open_in_terminal', { path }),
    clipboardCopyFiles: (paths, op) => invoke<void>('clipboard_copy_files', { paths, op }),
    clipboardReadFiles: () => invoke<{ op: 'copy' | 'cut'; paths: string[] } | null>('clipboard_read_files'),
    claimFile: (filePath) => invoke<void>('window_claim_file', { filePath }),
    releaseFile: (filePath) => invoke<void>('window_release_file', { filePath })
  },
  settings: {
    openGlobalFile: () => invoke<SettingsFileResult>('settings_open_global_file'),
    openModelsFile: () => invoke<SettingsFileResult>('axo_open_models_file')
  },
  shortcuts: { openGlobalFile: () => invoke<ShortcutsFileResult>('shortcuts_open_global_file') },
  deepLinks: {
    take: () => invoke<string[]>('deep_link_take'),
    onOpen: (handler) => onEvent<void>('deep-link-open', handler)
  },
  osDrop: {
    onEvent: (handler) => getCurrentWebview().onDragDropEvent(({ payload }) => handler(payload as OsDropEvent)),
    saveDroppedBytes: (bytes, suggestedName) =>
      invoke<string>('dnd_save_dropped_bytes', {
        bytes: Array.from(bytes),
        suggestedName
      })
  },
  remotes: {
    pair: (link, name) => invoke<RemoteSettings>('pair_remote', { link, name }),
    repair: (link, name) => invoke<RemoteSettings>('repair_remote', { link, name }),
    clientFingerprint: () => invoke<string>('remote_client_fingerprint'),
    status: (server) => invoke<RemoteStatus>('remote_status', { server }),
    reconnect: (server) => invoke<void>('remote_reconnect', { server }),
    rename: (server, name) => invoke<void>('rename_remote', { server, name }),
    remove: (server) => invoke<void>('remove_remote', { server }),
    onStatus: (handler) => onEvent<RemoteStatusEvent>('remote-status', handler)
  },
  runs: {
    onStatus: (handler) => onEvent<RunStatusEvent>('run-status', handler)
  },
  zoom: { setZoom: (level) => getCurrentWebview().setZoom(level) }
}

function localAssetUrl(folderPath: string, filePath: string): string {
  if (!folderPath.startsWith('/')) throw new Error('Expected a local asset folder')
  return convertFileSrc(`${folderPath.replace(/\/+$/, '')}/${filePath.replace(/^\/+/, '')}`)
}

export const desktopPlatform: Platform = {
  get clientId() {
    return getCurrentWindow().label
  },
  app: { version: getVersion },
  clipboard: { readText, writeText },
  links: { openExternal: openUrl },
  focus: { onChanged: (handler) => getCurrentWindow().onFocusChanged(({ payload }) => handler(payload)) },
  assets: {
    url: localAssetUrl,
    async load(folderPath, filePath, signal) {
      signal.throwIfAborted()
      if (splitRemotePath(folderPath)) {
        return loadStreamedAsset(folderPath, filePath, signal, async (request) => {
          const bytes = await invoke<ArrayBuffer | number[]>('file_read_bytes', { ...request })
          return bytes instanceof ArrayBuffer ? bytes : Uint8Array.from(bytes)
        })
      }
      return { url: localAssetUrl(folderPath, filePath), dispose() {} }
    }
  },
  native
}
