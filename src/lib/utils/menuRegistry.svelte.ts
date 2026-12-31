// Registry of open context/dropdown menu elements.
//
// Kept separate from modalRegistry so opening a menu does not trigger
// embedded browser occlusion, closeTransientModals(), or modal shortcuts.
// Uses SvelteSet so callers checking isAnyMenuOpen() wake reactively
// when the last open menu unmounts.

import { SvelteSet } from 'svelte/reactivity'

const openMenus = new SvelteSet<HTMLElement>()

/** Register a mounted menu element while it is open. */
export function registerMenu(node: HTMLElement): () => void {
  openMenus.add(node)
  return () => {
    openMenus.delete(node)
  }
}

/** True when any registered context menu or dropdown menu is currently open. */
export function isAnyMenuOpen(): boolean {
  return openMenus.size > 0
}
