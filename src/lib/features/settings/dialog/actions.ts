import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import * as dialog from './state.svelte'

export function openSettingsPage(page: string): void {
  dialog.openSettingsPage(page, getActiveFolderPath())
}

export function openExtensionSettings(target: dialog.ExtensionSettingsTarget): void {
  dialog.openExtensionSettings(target, getActiveFolderPath())
}
