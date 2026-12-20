import type { TerminalDescriptor } from '$lib/features/terminal/identity'
import { closeTerminal } from '$lib/features/workbench/actions.svelte'

let preview = $state.raw<TerminalDescriptor | null>(null)

export function getTerminalPreview() {
  return preview
}

export function showTerminalPreview(terminal: TerminalDescriptor) {
  preview ??= terminal
}

export function dismissTerminalPreview(terminal: TerminalDescriptor) {
  if (preview === terminal) preview = null
}

export async function closePreviewedRun(terminal: TerminalDescriptor) {
  await closeTerminal(terminal)
  dismissTerminalPreview(terminal)
}
