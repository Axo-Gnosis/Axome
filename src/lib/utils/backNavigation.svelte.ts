// Mobile back-gesture integration for Web (Android system back swipe / browser Back).
//
// Maintains a single SvelteKit shallow-routing history sentinel whenever any dismissible
// overlay, sub-view, or full-width mobile tab is active. When the user swipes Back,
// `popstate` consumes the sentinel and dismisses the single highest-priority active layer
// instead of navigating away from Axome; if another layer remains active underneath, a
// fresh sentinel is re-pushed on the next flush.

import { SvelteSet } from 'svelte/reactivity'
import { closeTopTransientModal, hasDismissibleModal } from './modalRegistry.svelte'

export type BackLayerPriority = 'popover' | 'subview' | 'pane'

export interface BackHandler {
  priority: BackLayerPriority
  isActive: () => boolean
  onBack: () => void
}

const handlers = new SvelteSet<BackHandler>()

export function registerBackHandler(handler: BackHandler): () => void {
  handlers.add(handler)
  return () => {
    handlers.delete(handler)
  }
}

function activeHandlerFor(priority: BackLayerPriority): BackHandler | null {
  const list = [...handlers]
  for (let i = list.length - 1; i >= 0; i--) {
    const handler = list[i]
    if (handler.priority === priority && handler.isActive()) return handler
  }
  return null
}

/** True when at least one overlay, sub-view, transient modal, or mobile pane can consume Back. */
export function hasActiveBackLayer(): boolean {
  if (hasDismissibleModal()) return true
  for (const handler of handlers) {
    if (handler.isActive()) return true
  }
  return false
}

/** Dismiss the single top-most active layer. Returns true if Back was handled. */
export function handleBackStep(): boolean {
  const popover = activeHandlerFor('popover')
  if (popover) {
    popover.onBack()
    return true
  }
  const subview = activeHandlerFor('subview')
  if (subview) {
    subview.onBack()
    return true
  }
  if (closeTopTransientModal()) return true
  const pane = activeHandlerFor('pane')
  if (pane) {
    pane.onBack()
    return true
  }
  return false
}

export interface BackSentinelHost {
  push: () => void
  back: () => void
  onStep: () => void
}

/**
 * Stateful controller for the single shallow-history sentinel.
 * Keeps `needsListener` true while any programmatic `back()` pop is still in flight so
 * disabling back navigation never strands `ignoringPops`.
 */
export function createBackSentinel(host: BackSentinelHost) {
  let sentinelActive = $state(false)
  let ignoringPops = $state(0)

  function popSentinel(): void {
    sentinelActive = false
    ignoringPops += 1
    host.back()
  }

  return {
    get needsListener(): boolean {
      return ignoringPops > 0
    },
    sync(enabled: boolean, hasLayer: boolean): void {
      if (!enabled) {
        if (sentinelActive) popSentinel()
        return
      }
      if (ignoringPops > 0) return
      if (hasLayer && !sentinelActive) {
        try {
          host.push()
          sentinelActive = true
        } catch {
          // Router not ready or running outside browser context.
        }
      } else if (!hasLayer && sentinelActive) {
        popSentinel()
      }
    },
    onPopState(): void {
      if (ignoringPops > 0) {
        ignoringPops -= 1
        return
      }
      if (!sentinelActive) return
      sentinelActive = false
      host.onStep()
    }
  }
}

/**
 * Syncs a single shallow history sentinel with `hasActiveBackLayer()` while `enabled()` is true.
 * Must be called during component initialization (`AppShell.svelte`).
 */
export function initMobileBackNavigation(enabled: () => boolean, pushSentinel: () => void): void {
  const sentinel = createBackSentinel({
    push: pushSentinel,
    back: () => window.history.back(),
    onStep: () => {
      handleBackStep()
    }
  })

  // Run sync before the listener effect so disabling while a sentinel is active
  // raises `needsListener` before the listener decides whether to detach.
  $effect(() => {
    const active = enabled()
    sentinel.sync(active, active && hasActiveBackLayer())
  })

  $effect(() => {
    if (!enabled() && !sentinel.needsListener) return
    const onPopState = () => sentinel.onPopState()
    window.addEventListener('popstate', onPopState)
    return () => {
      window.removeEventListener('popstate', onPopState)
    }
  })
}
