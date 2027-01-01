import type { Unsubscribe } from '$lib/api/client'
import type {
  BrowserColorScheme,
  BrowserConsoleEntry,
  BrowserNetworkEntry,
  BrowserTelemetry,
  BrowserThemeSync,
  OpenTarget,
  SettingsFileResult
} from '$lib/types/backend'

export interface BrowserViewBounds {
  x: number
  y: number
  width: number
  height: number
}

export interface BrowserViewState {
  id: string
  url: string
  title: string
  loading: boolean
  canGoBack: boolean
  canGoForward: boolean
  devtoolsOpen: boolean
  colorScheme: BrowserColorScheme
  consoleErrors: number
  failedRequests: number
  error?: string | null
}

export interface BrowserViewTelemetryEvent {
  id: string
  seq: number
  consoleEntries?: BrowserConsoleEntry[]
  networkEntries?: BrowserNetworkEntry[]
  clearedSeq?: number | null
  consoleErrors: number
  failedRequests: number
}

export interface BrowserViewNewTabEvent {
  sourceId: string
  url: string
}

export interface NativeBrowserPlatform {
  ensure(params: {
    id: string
    url: string
    bounds: BrowserViewBounds
    visible: boolean
    colorScheme: BrowserColorScheme
    reloadIfExisting?: boolean
  }): Promise<BrowserViewState>
  setBounds(id: string, bounds: BrowserViewBounds, visible: boolean): Promise<void>
  navigate(id: string, url: string): Promise<void>
  back(id: string): Promise<void>
  forward(id: string): Promise<void>
  reload(id: string): Promise<void>
  setColorScheme(id: string, scheme: BrowserColorScheme): Promise<void>
  toggleDevtools(id: string): Promise<boolean>
  telemetry(id: string, clear?: boolean): Promise<BrowserTelemetry>
  close(id: string): Promise<void>
  syncTheme(theme: BrowserThemeSync): Promise<void>
  onState(handler: (state: BrowserViewState) => void): Promise<Unsubscribe>
  onTelemetry(handler: (event: BrowserViewTelemetryEvent) => void): Promise<Unsubscribe>
  onNewTab(handler: (event: BrowserViewNewTabEvent) => void): Promise<Unsubscribe>
}

export type OsDropEvent =
  | { type: 'enter' | 'drop'; paths: string[]; position: { x: number; y: number } }
  | { type: 'over'; position: { x: number; y: number } }
  | { type: 'leave' }

export type LocalServiceStatus =
  | { state: 'starting' }
  | { state: 'connected' }
  | { state: 'reconnecting' }
  | { state: 'unavailable'; message: string; canStart: boolean }
  | { state: 'incompatible'; serviceProtocol: string }

export interface QuitRequest {
  attempt: number
  round: 'prepare' | 'validate'
}

export interface NativePlatform {
  service: {
    status(): Promise<LocalServiceStatus>
    onStatus(handler: (status: LocalServiceStatus) => void): Promise<Unsubscribe>
    restart(): Promise<void>
  }
  window: {
    create(): Promise<string>
    ready(): Promise<void>
    openTargetFinished(target: OpenTarget): Promise<void>
    onCloseRequested(handler: (event: { preventDefault(): void }) => Promise<void>): Promise<Unsubscribe>
    closeState(closing: boolean): Promise<boolean>
    quitWait(previous: QuitRequest | null): Promise<QuitRequest | null>
    quitFocus(attempt: number): Promise<void>
    quitVote(request: QuitRequest, approve: boolean): Promise<void>
    onOpenTarget(handler: (target: OpenTarget) => void): Promise<Unsubscribe>
    setDecorations(enabled: boolean): Promise<void>
    setTheme(theme: 'light' | 'dark' | null): Promise<void>
  }
  dialogs: {
    selectDirectory(): Promise<string | null>
    saveAs(options: {
      title?: string
      defaultPath?: string
      filters?: { name: string; extensions: string[] }[]
    }): Promise<string | null>
  }
  files: {
    reveal(path: string): Promise<void>
    openInTerminal(path: string): Promise<void>
    clipboardCopyFiles(paths: string[], op: 'copy' | 'cut'): Promise<void>
    clipboardReadFiles(): Promise<{ op: 'copy' | 'cut'; paths: string[] } | null>
  }
  settings: {
    openGlobalFile(): Promise<SettingsFileResult>
    openModelsFile(): Promise<SettingsFileResult>
  }
  shortcuts: { openGlobalFile(): Promise<SettingsFileResult> }
  theme: { openGlobalFile(): Promise<SettingsFileResult> }
  backgrounds: { openDir(): Promise<SettingsFileResult> }
  deepLinks: {
    take(): Promise<string[]>
    onOpen(handler: () => void): Promise<Unsubscribe>
  }
  osDrop: {
    onEvent(handler: (event: OsDropEvent) => void): Promise<Unsubscribe>
    saveDroppedBytes(bytes: Uint8Array, suggestedName: string): Promise<string>
  }
  zoom: { setZoom(level: number): Promise<void> }
  browser: NativeBrowserPlatform
}

export interface AssetHandle {
  url: string
  dispose(): void
}

export interface Platform {
  /** Desktop window label or an ephemeral web document ID. Do not persist the web ID. */
  readonly clientId: string
  app: { version(): Promise<string> }
  clipboard: { readText(): Promise<string>; writeText(text: string): Promise<void> }
  links: { openExternal(url: string): Promise<void> }
  focus: { onChanged(handler: (focused: boolean) => void): Promise<Unsubscribe> }
  assets: {
    load(folderPath: string, filePath: string, signal: AbortSignal): Promise<AssetHandle>
    /** Synchronous URL shortcut for local desktop assets only. */
    url?(folderPath: string, filePath: string): string
  }
  native: NativePlatform | null
}

let installed: Platform | undefined

/** Imports are safe before route setup; actual access needs explicit installation. */
export const platform: Platform = new Proxy({} as Platform, {
  get(_target, property) {
    if (!installed) throw new Error('Platform is not installed')
    return Reflect.get(installed, property)
  }
})

export function installPlatform(value: Platform): void {
  installed = value
}

export function requireNative(): NativePlatform {
  const native = platform.native
  if (!native) throw new Error('Native platform unavailable')
  return native
}
