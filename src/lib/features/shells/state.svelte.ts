import { backend } from '$lib/api/backend'
import { createFolderKeyedStore } from '$lib/state/folderKeyedStore.svelte'
import type { ShellListing, SettingsChangedEvent } from '$lib/types/backend'

export function launchLabel(preset: string | null): string {
  return preset ? `Terminal · ${preset}` : 'Terminal'
}

let listing = $state<ShellListing>({ shell: '', presets: [], default_preset: null })
const folderShells = createFolderKeyedStore<ShellListing>()

export async function loadShells() {
  try {
    listing = await backend.shells.list()
  } catch (error) {
    console.error('Failed to refresh shells:', error)
    throw error
  }
}

/** Folder detection uses its environment; the global listing remains the fallback. */
export async function loadShellsForFolder(folderPath: string, isActive: () => boolean = () => true) {
  const generation = folderShells.generation(folderPath)
  try {
    const nextListing = await backend.shells.listForFolder(folderPath)
    if (!isActive() || folderShells.generation(folderPath) !== generation) return
    folderShells.set(folderPath, nextListing)
  } catch (error) {
    console.warn(`Failed to load shells for ${folderPath}:`, error)
  }
}

export async function reloadShellListings(): Promise<void> {
  await Promise.all([loadShells(), ...Array.from(folderShells.keys(), (folderPath) => loadShellsForFolder(folderPath))])
}

export function refreshShellListings(event: SettingsChangedEvent): void {
  if (event.layer === 'global') {
    void reloadShellListings().catch(() => {})
  } else if (event.folder_path && folderShells.has(event.folder_path)) {
    void loadShellsForFolder(event.folder_path)
  }
}

export function getShellListing(folderPath: string | null): ShellListing {
  return (folderPath ? folderShells.get(folderPath) : undefined) ?? listing
}

export function releaseShellFolder(folderPath: string) {
  folderShells.delete(folderPath)
}

export function getDefaultShellLabel(folderPath: string): string {
  return launchLabel(getShellListing(folderPath).default_preset)
}
