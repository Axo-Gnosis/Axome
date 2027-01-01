import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import * as dialog from './state.svelte'

export function openSettingsPage(page: string): void {
  dialog.openSettingsPage(page, getActiveFolderPath())
}

/** Opens `page` for the host of `folderPath`, retargeting settings already open on another. */
export function openSettingsPageFor(page: string, folderPath: string | null): void {
  dialog.openSettingsPageFor(page, folderPath)
}

export function openExtensionSettings(target: dialog.ExtensionSettingsTarget): void {
  dialog.openExtensionSettings(target, getActiveFolderPath())
}

export function openArtifactSettings(target: dialog.ArtifactDetailTarget): void {
  dialog.openArtifactSettings(target, getActiveFolderPath())
}
