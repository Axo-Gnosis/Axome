import { isAnyResizeDragging } from '$lib/components/ui/resize-divider'
import { isAnyModalOpen } from '$lib/utils/modalRegistry.svelte'
import { getActiveOverlayElements, getOverlayVersion } from '$lib/utils/overlayRegistry.svelte'
import { rectsOverlap } from './occlusionGeometry'

export { rectsOverlap, type RectLike } from './occlusionGeometry'

const PORTAL_SELECTOR =
  '[data-bits-floating-content-wrapper], [data-dialog-overlay][data-state="open"], [data-dialog-content][data-state="open"]'

function isDirectBodyPortal(node: Element): boolean {
  return (
    node.hasAttribute('data-bits-floating-content-wrapper') ||
    node.hasAttribute('data-dialog-overlay') ||
    node.hasAttribute('data-dialog-content')
  )
}

function isClosedFloatingWrapper(el: Element): boolean {
  if (el.getAttribute('data-state') === 'closed') return true
  if (el.hasAttribute('data-bits-floating-content-wrapper')) {
    const child = el.firstElementChild
    if (child && child.getAttribute('data-state') === 'closed') return true
  }
  return false
}

function elementOverlapsViewport(el: Element, viewport: HTMLElement, vpRect: DOMRect): boolean {
  if (el === viewport || viewport.contains(el)) return false
  if (isClosedFloatingWrapper(el)) return false
  const rect = el.getBoundingClientRect()
  if (rect.width <= 0 || rect.height <= 0) return false
  const style = window.getComputedStyle(el)
  if (style.visibility === 'hidden' || style.display === 'none' || style.opacity === '0') return false
  return rectsOverlap(rect, vpRect)
}

/**
 * Observes modals, resize drags, registered floating overlays, and direct-body `bits-ui` portals
 * to determine whether a native GTK child webview covering `getViewport()` must currently be hidden.
 *
 * Uses a shallow `document.body` childList observer (never `subtree: true`) so streaming chat,
 * terminal rendering, and editor scrolling incur zero layout or selector work.
 */
export function createBrowserOcclusionObserver(
  getViewport: () => HTMLElement | null,
  onChange: (occluded: boolean) => void
): () => void {
  let disposed = false
  let rafId = 0
  let lastOccluded: boolean | null = null
  const trackedPortals = new Set<Element>()

  function collectBodyPortals(): Element[] {
    if (typeof document === 'undefined' || !document.body) return []
    const out: Element[] = []
    for (const child of document.body.children) {
      if (child.matches(PORTAL_SELECTOR)) {
        out.push(child)
      } else if (isDirectBodyPortal(child)) {
        out.push(child)
      }
    }
    return out
  }

  function computeOccluded(): boolean {
    if (typeof document === 'undefined') return true
    if (document.hidden) return true
    if (isAnyModalOpen()) return true
    if (isAnyResizeDragging()) return true

    const viewport = getViewport()
    if (!viewport) return true
    const vpRect = viewport.getBoundingClientRect()
    if (vpRect.width < 2 || vpRect.height < 2) return true

    for (const el of getActiveOverlayElements()) {
      if (elementOverlapsViewport(el, viewport, vpRect)) return true
    }

    for (const el of collectBodyPortals()) {
      if (elementOverlapsViewport(el, viewport, vpRect)) return true
    }

    return false
  }

  function evaluateNow(): void {
    if (disposed) return
    const next = computeOccluded()
    if (next !== lastOccluded) {
      lastOccluded = next
      onChange(next)
    }
  }

  function schedule(): void {
    if (disposed || rafId !== 0) return
    rafId = requestAnimationFrame(() => {
      rafId = 0
      evaluateNow()
    })
  }

  // Narrow attribute observer attached only to direct-body bits-ui portal wrappers while mounted.
  const portalAttrObserver = new MutationObserver(schedule)

  function syncTrackedPortals(): void {
    if (typeof document === 'undefined' || !document.body) return
    const current = new Set<Element>()
    for (const child of document.body.children) {
      if (isDirectBodyPortal(child)) current.add(child)
    }
    let changed = current.size !== trackedPortals.size
    if (!changed) {
      for (const el of current) {
        if (!trackedPortals.has(el)) {
          changed = true
          break
        }
      }
    }
    if (!changed) return
    portalAttrObserver.disconnect()
    trackedPortals.clear()
    for (const el of current) {
      trackedPortals.add(el)
      portalAttrObserver.observe(el, {
        attributes: true,
        subtree: true,
        attributeFilter: ['data-state', 'style']
      })
    }
    schedule()
  }

  const bodyObserver = new MutationObserver(() => {
    syncTrackedPortals()
    schedule()
  })
  if (typeof document !== 'undefined' && document.body) {
    bodyObserver.observe(document.body, { childList: true })
    syncTrackedPortals()
  }

  const cleanupReactive = $effect.root(() => {
    $effect(() => {
      void isAnyModalOpen()
      void isAnyResizeDragging()
      void getOverlayVersion()
      // React immediately when a modal, resize drag, or registered overlay changes so GTK hides before the first frame.
      evaluateNow()
      schedule()
    })
  })

  const onVisibility = () => evaluateNow()
  const onResize = () => schedule()
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', onVisibility)
  }
  if (typeof window !== 'undefined') {
    window.addEventListener('resize', onResize)
  }

  evaluateNow()

  return () => {
    disposed = true
    if (rafId !== 0) {
      cancelAnimationFrame(rafId)
      rafId = 0
    }
    cleanupReactive()
    bodyObserver.disconnect()
    portalAttrObserver.disconnect()
    trackedPortals.clear()
    if (typeof document !== 'undefined') {
      document.removeEventListener('visibilitychange', onVisibility)
    }
    if (typeof window !== 'undefined') {
      window.removeEventListener('resize', onResize)
    }
  }
}
