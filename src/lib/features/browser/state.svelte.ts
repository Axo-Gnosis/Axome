// Browser — one folder and file picker for navigation, a host-pinned selection, or a destination on any machine.
// A request made from a control passes that control as `anchor`: the picker then opens against it
// as a popover, and asking again from the same control closes it.

import { tick } from 'svelte'
import { backend } from '$lib/api/backend'
import { notify } from '$lib/features/notifications/state.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import { closeTransientModals, registerModal } from '$lib/utils/modalRegistry.svelte'
import { hostOf } from '$lib/utils/location'

export interface NavigateBrowserRequest {
  kind?: 'navigate'
  /** Start browsing inside this folder. */
  path?: string
  /** Start inside this machine's working directory; `null` is the local one. Wins over `path`. */
  host?: string | null
}

export interface SelectBrowserRequest {
  /** `select-file` lists files too; the folder being browsed can still be chosen whole. */
  kind: 'select-folder' | 'select-file'
  /** Start browsing here and keep selection on this path's host. */
  path: string
  host: string | null
  anchor?: HTMLElement
}

export interface DestinationBrowserRequest {
  kind: 'destination'
  /** The dialog's name, e.g. "Move Chat". */
  title: string
  /** The commit button's label, e.g. "Move Here". */
  action: string
  /** A folder that cannot be chosen: where the thing already is. */
  exclude: string
  /** What committing does beyond the button's words; shown in the footer. */
  note?: string
  anchor?: HTMLElement
  /** Commits to a canonical folder on any machine. Resolve true to close; a rejection shows in the picker. */
  run: (location: string) => Promise<boolean>
}

export type BrowserRequest = NavigateBrowserRequest | SelectBrowserRequest | DestinationBrowserRequest
export type BrowserSelection = { path: string; folder: boolean }

export function isSelection(request: BrowserRequest): request is SelectBrowserRequest {
  return request.kind === 'select-folder' || request.kind === 'select-file'
}

export function isDestination(request: BrowserRequest): request is DestinationBrowserRequest {
  return request.kind === 'destination'
}

let request = $state<BrowserRequest | null>(null)
let resolveSelection: ((selection: BrowserSelection | null) => void) | null = null
let selectionFocus: HTMLElement | null = null

export function isBrowserOpen(): boolean {
  return request !== null
}

export function getBrowserRequest(): BrowserRequest | null {
  return request
}

export function openBrowser(options: NavigateBrowserRequest = {}): void {
  const wasOpen = isBrowserOpen()
  closeBrowser()
  if (!wasOpen) closeTransientModals()
  request = { ...options }
}

/** Closes the picker a second press of its own control asked for; true when that was the case. */
function toggledOff(anchor: HTMLElement | undefined): boolean {
  const same = !!anchor && request !== null && 'anchor' in request && request.anchor === anchor
  closeBrowser()
  return same
}

function select(
  kind: SelectBrowserRequest['kind'],
  path: string,
  anchor?: HTMLElement
): Promise<BrowserSelection | null> {
  if (toggledOff(anchor)) return Promise.resolve(null)
  selectionFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
  const { promise, resolve } = Promise.withResolvers<BrowserSelection | null>()
  resolveSelection = resolve
  request = { kind, path, host: hostOf(path), anchor }
  return promise
}

/** Choose an existing folder without dismissing the dialog that requested it. */
export async function selectFolder(options: { path: string }): Promise<string | null> {
  return (await select('select-folder', options.path))?.path ?? null
}

/** Choose a file, or a whole folder, on `path`'s host, to attach. */
export function selectFile(options: { path: string; anchor?: HTMLElement }): Promise<BrowserSelection | null> {
  return select('select-file', options.path, options.anchor)
}

/** Choose a folder on any machine and act on it there; the picker stays open while `run` works. */
export function chooseDestination(options: Omit<DestinationBrowserRequest, 'kind'>): void {
  if (toggledOff(options.anchor)) return
  closeTransientModals()
  request = { kind: 'destination', ...options }
}

function finishSelection(selection: BrowserSelection | null): void {
  const resolve = resolveSelection
  const focusTarget = selectionFocus
  resolveSelection = null
  selectionFocus = null
  request = null
  resolve?.(selection)
  if (focusTarget) {
    // The awaiting dialog re-enables its fields after settlement, before focus returns.
    void tick().then(() => {
      if (!request && focusTarget.isConnected) focusTarget.focus({ preventScroll: true })
    })
  }
}

export function closeBrowser(): void {
  finishSelection(null)
}

/** All selection gestures canonicalize here; a replaced or cancelled request stays settled. */
export async function completeSelection(path: string, folder: boolean, opening: SelectBrowserRequest): Promise<void> {
  if (request !== opening) return
  if (hostOf(path) !== opening.host) {
    throw new Error('Select a folder on the same machine.')
  }
  // Files come from listing an already resolved folder.
  if (!folder) return finishSelection({ path, folder })
  const resolved = await backend.folders.resolve(path)
  if (request !== opening) return
  if (hostOf(resolved.path) !== opening.host) {
    throw new Error('Select a folder on the same machine.')
  }
  finishSelection({ path: resolved.path, folder })
}

/** Canonicalizes the chosen folder, then runs the destination's action on it. */
export async function completeDestination(path: string, opening: DestinationBrowserRequest): Promise<void> {
  if (request !== opening) return
  const resolved = await backend.folders.resolve(path)
  if (request !== opening) return
  if (resolved.path === opening.exclude) throw new Error('It is already in this folder.')
  let finished: boolean
  try {
    finished = await opening.run(resolved.path)
  } catch (error) {
    if (request === opening) throw error
    // The picker was replaced while the action ran; its failure still has to be seen.
    notify.error(`${opening.title} failed`, getErrorMessage(error))
    return
  }
  if (finished && request === opening) closeBrowser()
}

registerModal({ isOpen: isBrowserOpen, close: closeBrowser })
