import type { Unsubscribe } from '$lib/api/transport'
import type {
  OpenTarget,
  RunStatusEvent,
  RemoteSettings,
  RemoteStatus,
  RemoteStatusEvent,
  SettingsFileResult,
  ShortcutsFileResult
} from '$lib/types/backend'

export type OsDropEvent =
  | { type: 'enter' | 'drop'; paths: string[]; position: { x: number; y: number } }
  | { type: 'over'; position: { x: number; y: number } }
  | { type: 'leave' }

export type LocalServiceStatus =
  | { state: 'starting' }
  | { state: 'connected'; version: string }
  | { state: 'reconnecting' }
  | { state: 'unavailable'; message: string; canStart: boolean }
  | { state: 'incompatible'; serviceVersion: string }

export interface NativePlatform {
  service: {
    status(): Promise<LocalServiceStatus>
    onStatus(handler: (status: LocalServiceStatus) => void): Promise<Unsubscribe>
    retry(): Promise<void>
    restart(): Promise<void>
    stop(): Promise<void>
  }
  window: {
    create(): Promise<string>
    ready(): Promise<void>
    /** Project folders this window has open, for external file routing. */
    setOpenFolders(folders: string[]): Promise<void>
    openTargetFinished(target: OpenTarget): Promise<void>
    onCloseRequested(handler: (event: { preventDefault(): void }) => void): Promise<Unsubscribe>
    onOpenTarget(handler: (target: OpenTarget) => void): Promise<Unsubscribe>
    setDecorations(enabled: boolean): Promise<void>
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
    claimFile(filePath: string): Promise<void>
    releaseFile(filePath: string): Promise<void>
  }
  settings: {
    openGlobalFile(): Promise<SettingsFileResult>
    openModelsFile(): Promise<SettingsFileResult>
  }
  shortcuts: { openGlobalFile(): Promise<ShortcutsFileResult> }
  deepLinks: {
    take(): Promise<string[]>
    onOpen(handler: () => void): Promise<Unsubscribe>
  }
  osDrop: {
    onEvent(handler: (event: OsDropEvent) => void): Promise<Unsubscribe>
    saveDroppedBytes(bytes: Uint8Array, suggestedName: string): Promise<string>
  }
  remotes: {
    pair(link: string, name: string): Promise<RemoteSettings>
    repair(link: string, name: string): Promise<RemoteSettings>
    clientFingerprint(): Promise<string>
    status(server: string): Promise<RemoteStatus>
    reconnect(server: string): Promise<void>
    rename(server: string, name: string): Promise<void>
    remove(server: string): Promise<void>
    onStatus(handler: (event: RemoteStatusEvent) => void): Promise<Unsubscribe>
  }
  runs: {
    onStatus(handler: (event: RunStatusEvent) => void): Promise<Unsubscribe>
  }
  zoom: { setZoom(level: number): Promise<void> }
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
