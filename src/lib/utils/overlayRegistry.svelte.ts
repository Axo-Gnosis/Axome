// Floating overlay registry for native GTK child-webview occlusion.
//
// Axome's own floating chrome (floating LeftSidebar, NotificationToasts, PromptSuggestions,
// StippleTuner) registers here so the browser pane can check rect overlap reactively without
// running a document-wide MutationObserver or scraping unrelated DOM selectors.

import { untrack } from 'svelte'
import { SvelteSet } from 'svelte/reactivity'

export interface OverlayHandle {
  getElements: () => readonly (Element | null | undefined)[]
  isActive?: () => boolean
}

const overlays = new SvelteSet<OverlayHandle>()
let version = $state(0)

function bumpVersion(): void {
  version = untrack(() => version) + 1
}

export function registerOverlay(handle: OverlayHandle): () => void {
  overlays.add(handle)
  bumpVersion()
  return () => {
    overlays.delete(handle)
    bumpVersion()
  }
}

/** Call when a registered overlay moves or finishes a CSS transition. */
export function notifyOverlayGeometryChanged(): void {
  bumpVersion()
}

export function getOverlayVersion(): number {
  return version
}

export function getActiveOverlayElements(): Element[] {
  void version
  const out: Element[] = []
  for (const handle of overlays) {
    if (handle.isActive && !handle.isActive()) continue
    for (const el of handle.getElements()) {
      if (el) out.push(el)
    }
  }
  return out
}
