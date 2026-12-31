import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { getVersion } from '@tauri-apps/api/app'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { readText, writeText } from '@tauri-apps/plugin-clipboard-manager'
import { save } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import { hostOf } from '$lib/utils/location'
import { loadStreamedAsset } from './assets'
import { backend } from '$lib/api/backend'
import type { BrowserTelemetry, OpenTarget, SettingsFileResult } from '$lib/types/backend'
import type {
  BrowserViewNewTabEvent,
  BrowserViewState,
  BrowserViewTelemetryEvent,
  NativePlatform,
  OsDropEvent,
  Platform
} from './index'

function onEvent<T>(name: string, handler: (payload: T) => void): Promise<() => void> {
  return listen<T>(name, ({ payload }) => handler(payload))
}

function onWindowEvent<T>(name: string, handler: (payload: T) => void): Promise<() => void> {
  return getCurrentWindow().listen<T>(name, ({ payload }) => handler(payload))
}

async function openSettingsFile(created: Promise<SettingsFileResult>): Promise<SettingsFileResult> {
  const result = await created
  await invoke<void>('open_path', { path: result.path })
  return result
}

// Capture navigation identity before waiting for a service connection or listeners.
const generation = invoke<string>('window_generation')

async function windowCommand<T>(command: string, args: Record<string, unknown>): Promise<T> {
  return invoke(command, { generation: await generation, ...args })
}

const native: NativePlatform = {
  service: {
    status: () => invoke('local_service_status'),
    onStatus: (handler) => onEvent('local-service-status', handler),
    restart: () => invoke('local_service_restart')
  },
  window: {
    create: () => invoke<string>('window_create'),
    ready: () => invoke<void>('window_ready'),
    openTargetFinished: (target) => invoke<void>('window_open_target_finished', { target }),
    onCloseRequested: (handler) => getCurrentWindow().onCloseRequested(handler),
    closeState: (closing) => windowCommand('window_close_state', { closing }),
    quitWait: (previous) => windowCommand('window_quit_wait', { previous }),
    quitFocus: (attempt) => windowCommand('window_quit_focus', { attempt }),
    quitVote: (request, approve) => windowCommand('window_quit_vote', { request, approve }),
    onOpenTarget: (handler) => onWindowEvent<OpenTarget>('open-target', handler),
    setDecorations: (enabled) => getCurrentWindow().setDecorations(enabled),
    setTheme: (theme) => getCurrentWindow().setTheme(theme)
  },
  dialogs: {
    selectDirectory: () => invoke<string | null>('folder_select_directory'),
    saveAs: (options) => save(options)
  },
  files: {
    reveal: (path) => invoke<void>('file_reveal', { path }),
    async openInTerminal(path) {
      if (hostOf(path)) throw new Error('External terminals require a local folder')
      const env = await backend.folders.env(path)
      await invoke<void>('folder_open_in_terminal', { path, env })
    },
    clipboardCopyFiles: (paths, op) => invoke<void>('clipboard_copy_files', { paths, op }),
    clipboardReadFiles: () => invoke<{ op: 'copy' | 'cut'; paths: string[] } | null>('clipboard_read_files')
  },
  settings: {
    openGlobalFile: () => openSettingsFile(backend.settings.createGlobalFile()),
    openModelsFile: () => openSettingsFile(backend.settings.createModelsFile())
  },
  shortcuts: { openGlobalFile: () => openSettingsFile(backend.shortcuts.createGlobalFile()) },
  theme: { openGlobalFile: () => openSettingsFile(backend.theme.createGlobalFile()) },
  backgrounds: { openDir: () => openSettingsFile(backend.backgrounds.ensureDir()) },
  deepLinks: {
    take: () => invoke<string[]>('deep_link_take'),
    onOpen: (handler) => onEvent<void>('deep-link-open', handler)
  },
  osDrop: {
    onEvent: (handler) => getCurrentWebview().onDragDropEvent(({ payload }) => handler(payload as OsDropEvent)),
    saveDroppedBytes: (bytes, suggestedName) =>
      invoke<string>('dnd_save_dropped_bytes', bytes, {
        headers: { 'x-axome-name': encodeURIComponent(suggestedName) }
      })
  },
  zoom: { setZoom: (level) => getCurrentWebview().setZoom(level) },
  browser: {
    ensure: ({ id, url, bounds, visible, colorScheme, reloadIfExisting }) =>
      invoke<BrowserViewState>('browser_view_ensure', {
        id,
        url,
        bounds,
        visible,
        colorScheme,
        reloadIfExisting
      }),
    setBounds: (id, bounds, visible) => invoke<void>('browser_view_set_bounds', { id, bounds, visible }),
    navigate: (id, url) => invoke<void>('browser_view_navigate', { id, url }),
    back: (id) => invoke<void>('browser_view_back', { id }),
    forward: (id) => invoke<void>('browser_view_forward', { id }),
    reload: (id) => invoke<void>('browser_view_reload', { id }),
    setColorScheme: (id, scheme) => invoke<void>('browser_view_set_color_scheme', { id, scheme }),
    toggleDevtools: (id) => invoke<boolean>('browser_view_toggle_devtools', { id }),
    telemetry: (id, clear = false) => invoke<BrowserTelemetry>('browser_view_telemetry', { id, clear }),
    close: (id) => invoke<void>('browser_view_close', { id }),
    syncTheme: (theme) => invoke<void>('browser_view_sync_theme', { theme }),
    onState: (handler) => onWindowEvent<BrowserViewState>('browser-view-state', handler),
    onTelemetry: (handler) => onWindowEvent<BrowserViewTelemetryEvent>('browser-view-telemetry', handler),
    onNewTab: (handler) => onWindowEvent<BrowserViewNewTabEvent>('browser-view-new-tab', handler)
  }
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
      if (hostOf(folderPath)) {
        return loadStreamedAsset(folderPath, filePath, signal)
      }
      return { url: localAssetUrl(folderPath, filePath), dispose() {} }
    }
  },
  native
}
