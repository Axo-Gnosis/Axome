import { SvelteMap } from 'svelte/reactivity'
import { setSidebarCollapsed, setSidebarView } from '$lib/features/app-shell/sidebar/state.svelte'

/** What a folder's Notes view should do when it next shows: open capture, or reveal a note. */
export type NotesCommand = { sequence: number } & ({ kind: 'capture' } | { kind: 'reveal'; id: string })

// One pending command per folder, last request wins; the folder's sidebar consumes it once.
const pending = new SvelteMap<string, NotesCommand>()
let sequence = 0

function request(folderPath: string, command: NotesCommand): void {
  pending.set(folderPath, command)
  setSidebarView('notes')
  setSidebarCollapsed(false)
}

/** Shows the Notes view with the capture card focused; a repeat while it is open refocuses it. */
export function startNewNote(folderPath: string): void {
  request(folderPath, { kind: 'capture', sequence: ++sequence })
}

/** Shows the Notes view, scrolled to a note with a brief highlight. */
export function revealNote(folderPath: string, id: string): void {
  request(folderPath, { kind: 'reveal', id, sequence: ++sequence })
}

export function getNotesCommand(folderPath: string): NotesCommand | null {
  return pending.get(folderPath) ?? null
}

/** The sidebar handled the command; a later remount must not repeat it. */
export function consumeNotesCommand(folderPath: string, command: NotesCommand): void {
  if (pending.get(folderPath) === command) pending.delete(folderPath)
}

export function releaseNotesNavigation(folderPath: string): void {
  pending.delete(folderPath)
}
