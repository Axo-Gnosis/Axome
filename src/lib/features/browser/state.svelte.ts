// Browser — one location palette for navigation or a host-pinned folder selection.

import { tick } from 'svelte'
import { backend } from '$lib/api/backend'
import { closeTransientModals, registerModal } from '$lib/utils/modalRegistry.svelte'
import { serverOf } from '$lib/utils/paths'

export interface NavigateBrowserRequest {
  kind?: 'navigate'
  /** Start browsing inside this folder. */
  path?: string
  /** Start inside this host's working directory; `null` is this host. Wins over `path`. */
  server?: string | null
}

export interface SelectBrowserRequest {
  /** `select-file` lists files too; the folder being browsed can still be chosen whole. */
  kind: 'select-folder' | 'select-file'
  /** Start browsing here and keep selection on this path's host. */
  path: string
  server: string | null
}

export type BrowserRequest = NavigateBrowserRequest | SelectBrowserRequest
export type BrowserSelection = { path: string; folder: boolean }

export function isSelection(request: BrowserRequest): request is SelectBrowserRequest {
  return request.kind === 'select-folder' || request.kind === 'select-file'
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

function select(kind: SelectBrowserRequest['kind'], path: string): Promise<BrowserSelection | null> {
  closeBrowser()
  selectionFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
  const { promise, resolve } = Promise.withResolvers<BrowserSelection | null>()
  resolveSelection = resolve
  request = { kind, path, server: serverOf(path) }
  return promise
}

/** Choose an existing folder without dismissing the dialog that requested it. */
export async function selectFolder(options: { path: string }): Promise<string | null> {
  return (await select('select-folder', options.path))?.path ?? null
}

/** Choose a file, or a whole folder, on `path`'s host. */
export function selectFile(options: { path: string }): Promise<BrowserSelection | null> {
  return select('select-file', options.path)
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
  if (serverOf(path) !== opening.server) {
    throw new Error('Select a folder on the initiating host.')
  }
  // Files come from listing an already resolved folder.
  if (!folder) return finishSelection({ path, folder })
  const resolved = await backend.folders.resolve(path)
  if (request !== opening) return
  if (serverOf(resolved.path) !== opening.server) {
    throw new Error('Select a folder on the initiating host.')
  }
  finishSelection({ path: resolved.path, folder })
}

registerModal({ isOpen: isBrowserOpen, close: closeBrowser })
