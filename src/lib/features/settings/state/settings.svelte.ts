import { backend } from '$lib/api/backend'
import { invalidateLspServerEntries, restartLspServerDefinition } from '$lib/features/editor/lsp/registry'
import type {
  FormattingSettings,
  LspServerConfig,
  MemorySettings,
  NixSettings,
  PredictSettings,
  SettingsPayload,
  ShareSettings,
  ShellConfig,
  TypographySettings,
  WindowSettings
} from '$lib/types/backend'

import { hostRootKey } from '$lib/utils/location'

let settings = $state<SettingsPayload | null>(null)
/**
 * Remote folder whose paired service owns the host sections in `settings`, or null
 * for the local service. Reads, writes and the dialog caption all
 * follow it, so what is on screen and the file a save lands in agree even
 * while the active folder moves under an in-flight request.
 */
let settingsHost = $state<string | null>(null)
let inFlightLoad: { host: string | null; promise: Promise<SettingsPayload> } | null = null
let loadGeneration = 0

type DesktopSettings = Pick<SettingsPayload, 'window' | 'typography' | 'predict' | 'sharing'>
/** Load window settings from the local service so a paired service outage cannot affect fonts or chrome. */
let desktopSettings = $state<DesktopSettings | null>(null)
let desktopGeneration = 0

export function getSettings() {
  return settings
}

export function getDesktopSettings() {
  return desktopSettings
}

export async function loadDesktopSettings(): Promise<SettingsPayload> {
  // The newest read wins, as with `loadGeneration`.
  const request = ++desktopGeneration
  const local = await backend.settings.get()
  if (request === desktopGeneration) {
    desktopSettings = {
      window: local.window,
      typography: local.typography,
      predict: local.predict,
      sharing: local.sharing
    }
  }
  return local
}

// Global settings use the paired host's root, never the folder-effective
// layer. During recovery the shared pass already updates desktop settings.
async function fetchSettings(host: string | null, hostOnly: boolean): Promise<SettingsPayload> {
  if (!host) return loadDesktopSettings()
  const remote = backend.settings.get(host)
  if (hostOnly) return remote
  const [settings] = await Promise.all([remote, loadDesktopSettings()])
  return settings
}

export function invalidateSettingsLoad(): void {
  loadGeneration++
  inFlightLoad = null
}

export async function loadSettings(folderPath: string | null, hostOnly = false): Promise<SettingsPayload> {
  // Read the global layer that the setters write: the paired service for
  // a remote folder, the local service otherwise.
  const host = hostRootKey(folderPath)
  if (inFlightLoad?.host === host) return inFlightLoad.promise

  // The newest request owns the store: a slow response for a host the user
  // has since left must never replace the host they are editing now.
  const request = ++loadGeneration
  const promise = fetchSettings(host, hostOnly)
  inFlightLoad = { host, promise }
  try {
    const next = await promise
    if (request === loadGeneration) {
      settings = next
      settingsHost = host
    }
    return next
  } finally {
    if (inFlightLoad?.promise === promise) inFlightLoad = null
  }
}

let windowSaves: Promise<unknown> = Promise.resolve()

/** Merges `patch` into the local service's window settings. Saves run in order so each merges into the last saved value. */
export function patchWindowSettings(patch: Partial<WindowSettings>): Promise<void> {
  const save = windowSaves.then(async () => {
    if (!desktopSettings) throw new Error('Window settings have not loaded')
    const saved = await backend.settings.setWindow({ ...desktopSettings.window, ...patch })
    if (desktopSettings) desktopSettings = { ...desktopSettings, window: saved }
  })
  windowSaves = save.catch(() => {})
  return save
}

export async function saveTypographySettings(nextSettings: TypographySettings) {
  const saved = await backend.settings.setTypography(nextSettings)
  if (desktopSettings) desktopSettings = { ...desktopSettings, typography: saved }
  return saved
}

export async function savePredictSettings(nextSettings: PredictSettings) {
  const saved = await backend.settings.setPredict(nextSettings)
  if (desktopSettings) desktopSettings = { ...desktopSettings, predict: saved }
  if (settings && settingsHost === null) settings = { ...settings, predict: saved }
  return saved
}

export async function saveSharingSettings(nextSettings: ShareSettings) {
  const saved = await backend.settings.setSharing(nextSettings)
  if (desktopSettings) desktopSettings = { ...desktopSettings, sharing: saved }
  if (settings && settingsHost === null) settings = { ...settings, sharing: saved }
  return saved
}

export async function saveHostSection<T>(
  host: string | null,
  write: (folder?: string) => Promise<T>,
  merge: (current: SettingsPayload, saved: T) => SettingsPayload
): Promise<T> {
  const saved = await write(host ?? undefined)
  if (settings && settingsHost === host) settings = merge(settings, saved)
  return saved
}

export async function saveNixSettings(nextSettings: NixSettings, host: string | null) {
  return saveHostSection(
    host,
    (folder) => backend.settings.setNix(nextSettings, folder),
    (current, saved) => ({
      ...current,
      nix: saved
    })
  )
}

export async function saveMemorySettings(nextSettings: MemorySettings, host: string | null) {
  return saveHostSection(
    host,
    (folder) => backend.settings.setMemory(nextSettings, folder),
    (current, saved) => ({
      ...current,
      memory: saved
    })
  )
}

export async function saveFormattingSettings(nextSettings: FormattingSettings, host: string | null) {
  return saveHostSection(
    host,
    (folder) => backend.settings.setFormatting(nextSettings, folder),
    (current, saved) => ({
      ...current,
      formatting: saved
    })
  )
}

export async function saveShellConfig(config: ShellConfig, host: string | null) {
  return saveHostSection(
    host,
    (folder) => backend.settings.setShellConfig(config, folder),
    (current, saved) => ({ ...current, shell: { ...current.shell, ...saved } })
  )
}

export async function saveLspServerConfig(nextConfig: LspServerConfig, host: string | null): Promise<LspServerConfig> {
  const saved = await saveHostSection(
    host,
    (folder) => backend.lsp.setServerConfig(nextConfig, folder),
    (current, saved) => {
      const { serverDefinitionId, ...config } = saved
      return {
        ...current,
        lsp: { ...current.lsp, servers: { ...current.lsp.servers, [serverDefinitionId]: config } }
      }
    }
  )
  invalidateLspServerEntries()
  await restartLspServerDefinition(saved.serverDefinitionId)
  return saved
}

/**
 * Remote folder whose paired service owns the loaded host sections, or null for the
 * local service. Host-section editors key their drafts on it so a workspace switch
 * re-seeds them from the new owner's values instead of writing the old ones.
 */
export function getSettingsHost(): string | null {
  return settingsHost
}
