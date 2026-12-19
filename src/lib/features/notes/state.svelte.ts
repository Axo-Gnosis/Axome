import { untrack } from 'svelte'
import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { partsText } from '$lib/features/chat/parts/parts'
import { notify } from '$lib/features/notifications/state.svelte'
import { createFolderKeyedStore } from '$lib/state/folderKeyedStore.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import type { Note, NoteInput } from '$lib/types/backend'

/** `loaded`: a list has arrived at least once, so `notes` is usable (an empty list included). */
const lists = createFolderKeyedStore<{ notes: Note[]; loaded: boolean; error: string | null }>()
const refreshQueues = new Map<string, { again: boolean; promise: Promise<void> }>()
// Numbers every list request, so a write can wait for one that started after it finished.
let listSequence = 0

export function getNotes(folderPath: string): Note[] {
  return lists.get(folderPath)?.notes ?? []
}

export function getNote(folderPath: string, id: string): Note | null {
  return getNotes(folderPath).find((note) => note.id === id) ?? null
}

/** A list has arrived, so a missing note is really gone rather than not loaded or unreadable. */
export function hasNotesList(folderPath: string): boolean {
  return lists.get(folderPath)?.loaded ?? false
}

/** Only cached rows from a restored snapshot are showing: display them, but act on nothing until the list arrives. */
export function isNotesPreview(folderPath: string): boolean {
  const entry = lists.get(folderPath)
  return !!entry && !entry.loaded && entry.notes.length > 0
}

export function getNotesError(folderPath: string): string | null {
  return lists.get(folderPath)?.error ?? null
}

/** Restore display rows only; edits require the new claim's list. */
export function warmNotes(folderPath: string, notes: Note[]): void {
  if (!lists.has(folderPath)) lists.set(folderPath, { notes, loaded: false, error: null })
  void ensureNotes(folderPath)
}

/**
 * Loads a folder's notes once and resolves whether a usable list exists. A cache hit asks the
 * backend nothing; a running load is joined; a failed first load retries on the next call.
 * Later changes arrive through `refreshNotesForFolder`.
 */
export function ensureNotes(folderPath: string): Promise<boolean> {
  return untrack(() => {
    const entry = lists.get(folderPath)
    if (entry?.loaded) return Promise.resolve(true)
    if (!entry) lists.set(folderPath, { notes: [], loaded: false, error: null })
    const generation = lists.generation(folderPath)
    const running = refreshQueues.get(folderPath)?.promise ?? refreshNotesForFolder(folderPath)
    return running.then(() => lists.generation(folderPath) === generation && !!lists.get(folderPath)?.loaded)
  })
}

/**
 * Reloads a loaded folder; calls during a reload coalesce into one trailing reload, which starts
 * after the call. Resolves once no reload is pending.
 */
export function refreshNotesForFolder(folderPath: string): Promise<void> {
  if (!lists.has(folderPath)) return Promise.resolve()
  const existing = refreshQueues.get(folderPath)
  if (existing) {
    existing.again = true
    return existing.promise
  }
  const generation = lists.generation(folderPath)
  const queue = { again: false, promise: Promise.resolve() }
  const current = () => lists.generation(folderPath) === generation && refreshQueues.get(folderPath) === queue
  refreshQueues.set(folderPath, queue)
  queue.promise = (async () => {
    try {
      do {
        queue.again = false
        const sequence = ++listSequence
        try {
          const notes = await backend.notes.list(folderPath)
          if (current()) {
            settleWrites(folderPath, sequence)
            lists.patch(folderPath, { notes, loaded: true, error: null })
          }
        } catch (error) {
          if (current()) {
            if (!hasNotesList(folderPath)) lists.patch(folderPath, { notes: [] })
            lists.patch(folderPath, { error: getErrorMessage(error) })
          }
        }
      } while (current() && queue.again)
    } finally {
      // Synchronously with the last pass, so a later call never joins a finished queue.
      if (refreshQueues.get(folderPath) === queue) refreshQueues.delete(folderPath)
    }
  })()
  return queue.promise
}

export function releaseNoteFolder(folderPath: string): void {
  lists.delete(folderPath)
  refreshQueues.delete(folderPath)
}

/**
 * Every whitespace-separated term must match: `#tag` matches a tag exactly, any other
 * term is a case-insensitive substring of the note's text, title or a tag.
 */
export function searchNotes(folderPath: string, query: string): Note[] {
  const notes = getNotes(folderPath)
  const terms = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (!terms.length) return notes
  return notes.filter((note) => {
    const text = `${partsText(note.parts)}\n${note.title}`.toLowerCase()
    return terms.every((term) =>
      term.startsWith('#') && term.length > 1
        ? note.tags.includes(term.slice(1))
        : text.includes(term) || note.tags.some((tag) => tag.includes(term))
    )
  })
}

export type TagCount = { tag: string; count: number }

/** Tags in use with their open-note count, most used first. */
export function tagCounts(notes: Note[]): TagCount[] {
  const counts = new Map<string, number>()
  for (const note of notes) {
    for (const tag of note.tags) counts.set(tag, (counts.get(tag) ?? 0) + (note.archived ? 0 : 1))
  }
  return [...counts]
    .map(([tag, count]) => ({ tag, count }))
    .sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag))
}

export function noteInput(note: Note): NoteInput {
  return { id: note.id, parts: note.parts, tags: note.tags, color: note.color, pinned: note.pinned }
}

// SINGLE-NOTE WRITES // a whole-record save or delete fences its note until a list started after
// it finished arrives, so nothing edits or writes that note from a stale cached row. Fences are
// keyed by folder and note, not by cache generation: releasing a folder drops its list, never a
// write still running. Not a cross-window or folder-wide (tag rename) ordering protocol.

/** `after`: the list sequence when the write finished; null while it runs. */
const writes = new SvelteMap<string, { after: number | null }>()
const writeKey = (folderPath: string, id: string) => `${folderPath}\0${id}`

/** A save or delete of this note is unfinished or not yet reflected in the list. */
export function isNoteWriting(folderPath: string, id: string): boolean {
  return writes.has(writeKey(folderPath, id))
}

function settleWrites(folderPath: string, sequence: number): void {
  for (const [key, write] of writes) {
    if (key.startsWith(folderPath + '\0') && write.after !== null && sequence > write.after) writes.delete(key)
  }
}

/**
 * Runs one single-note write. A thrown error never proves the write did not happen (a lost
 * acknowledgement looks the same), so it is reported as unknown and the list is reloaded to show
 * what is there now. Either way the fence lifts only with a list newer than the write's end.
 */
async function writeNote<T extends { cleanupWarning: string | null }>(
  folderPath: string,
  id: string | null,
  action: string,
  run: () => Promise<T>
): Promise<T | null> {
  const key = id === null ? null : writeKey(folderPath, id)
  if (key && writes.has(key)) {
    notify.error(`Cannot ${action} yet`, 'An earlier change to this note is still being saved.')
    return null
  }
  const write = { after: null as number | null }
  if (key) writes.set(key, write)
  try {
    const result = await run()
    if (result.cleanupWarning) notify.warning(`Note ${action}d with a warning`, result.cleanupWarning)
    return result
  } catch (error) {
    notify.error(
      `Could not confirm the note was ${action}d`,
      `${getErrorMessage(error)}\nCheck the Notes list before trying again: the change may or may not have been made.`
    )
    return null
  } finally {
    write.after = listSequence
    await refreshNotesForFolder(folderPath)
  }
}

/** The saved note, or null when the outcome is unconfirmed (already reported). */
export async function saveNote(folderPath: string, input: NoteInput): Promise<Note | null> {
  const saved = await writeNote(folderPath, input.id, 'save', () => backend.notes.save(folderPath, input))
  return saved?.note ?? null
}

/** Whether the delete is confirmed (failures are already reported). */
export async function deleteNote(folderPath: string, noteId: string): Promise<boolean> {
  return !!(await writeNote(folderPath, noteId, 'delete', () => backend.notes.delete(folderPath, noteId)))
}

async function mutate<T>(action: string, run: () => Promise<T>): Promise<T | null> {
  try {
    return await run()
  } catch (error) {
    notify.error(`Failed to ${action}`, getErrorMessage(error))
    return null
  }
}

export function archiveNote(folderPath: string, noteId: string, archived: boolean): Promise<void | null> {
  return mutate(archived ? 'archive note' : 'unarchive note', () => backend.notes.archive(folderPath, noteId, archived))
}

export function renameTag(folderPath: string, from: string, to: string): Promise<void | null> {
  return mutate('rename tag', () => backend.notes.renameTag(folderPath, from, to))
}

export function removeTag(folderPath: string, tag: string): Promise<void | null> {
  return mutate('remove tag', () => backend.notes.renameTag(folderPath, tag, null))
}

/** The composer's `#` picker rows: matching open notes. Empty until a list arrives, so a cached preview is never offered. */
export function pickNotes(folderPath: string, query: string): { id: string; label: string; detail?: string }[] {
  if (!hasNotesList(folderPath)) return []
  return searchNotes(folderPath, query)
    .filter((note) => !note.archived)
    .slice(0, 50)
    .map((note) => ({ id: note.id, label: note.title, detail: note.tags.map((tag) => '#' + tag).join(' ') }))
}
