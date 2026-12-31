import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  computeOverscrollTop,
  nextReadingModeOnScroll,
  restoreScrollAnchor,
  type ScrollAnchor
} from './scrollAnchor'
import { isInteractiveControl, movedPastDragThreshold } from './turnWindow.svelte'

function fakeViewport(scrollTop = 0, top = 0) {
  const contained = new Set<object>()
  const viewport = {
    scrollTop,
    contains(node: object) {
      return contained.has(node)
    },
    getBoundingClientRect() {
      return { top }
    }
  }
  return { viewport: viewport as unknown as HTMLElement, contained }
}

function fakeElement(top: number, isConnected: boolean, rectCount = 1) {
  return {
    isConnected,
    getClientRects() {
      return { length: rectCount }
    },
    getBoundingClientRect() {
      return { top }
    }
  } as unknown as HTMLElement
}

test('restoreScrollAnchor returns false when all candidates are disconnected or hidden', () => {
  const { viewport, contained } = fakeViewport(400)
  const disconnected = fakeElement(120, false, 1)
  const hidden = fakeElement(120, true, 0)
  const outside = fakeElement(120, true, 1)
  contained.add(disconnected)
  contained.add(hidden)
  // `outside` is intentionally not contained by viewport.

  const anchor: ScrollAnchor = {
    candidates: [
      { element: disconnected, offset: 50 },
      { element: hidden, offset: 50 },
      { element: outside, offset: 50 }
    ]
  }
  assert.equal(restoreScrollAnchor(viewport, anchor), false)
  assert.equal(viewport.scrollTop, 400)
})

test('restoreScrollAnchor skips disconnected candidates, restores connected fallback, and applies pending scroll', () => {
  const { viewport, contained } = fakeViewport(400, 100)
  const disconnected = fakeElement(100, false, 1)
  const fallback = fakeElement(260, true, 1) // 160px below viewport top
  contained.add(disconnected)
  contained.add(fallback)

  const anchor: ScrollAnchor = {
    candidates: [
      { element: disconnected, offset: 40 },
      { element: fallback, offset: 120 }
    ]
  }
  // Expected target offset: 120 - 10 (pending) = 110; current offset: 160; delta: +50.
  assert.equal(restoreScrollAnchor(viewport, anchor, 10), true)
  assert.equal(viewport.scrollTop, 450)
})

test('nextReadingModeOnScroll never flips anchor to follow on layout shrink clamp', () => {
  // Content shrank from 5000 to 4400 while reading near bottom; browser clamped scrollTop 4000 -> 3700 (at maxTop).
  assert.equal(
    nextReadingModeOnScroll({
      mode: 'anchor',
      scrollTop: 3700,
      scrollHeight: 4400,
      clientHeight: 700,
      lastScrollTop: 4000,
      lastScrollHeight: 5000,
      userScrolledDown: false
    }),
    'anchor'
  )
  // Even if a downward nudge lands in the same shrink frame, keep anchor.
  assert.equal(
    nextReadingModeOnScroll({
      mode: 'anchor',
      scrollTop: 3700,
      scrollHeight: 4400,
      clientHeight: 700,
      lastScrollTop: 3680,
      lastScrollHeight: 5000,
      userScrolledDown: true
    }),
    'anchor'
  )
  // Clamped to maxTop when lastScrollTop was past the new maxTop stays anchored.
  assert.equal(
    nextReadingModeOnScroll({
      mode: 'anchor',
      scrollTop: 3700,
      scrollHeight: 4400,
      clientHeight: 700,
      lastScrollTop: 3900,
      lastScrollHeight: 4400,
      userScrolledDown: true
    }),
    'anchor'
  )
})

test('nextReadingModeOnScroll switches between anchor and follow only on explicit navigation', () => {
  // Downward user scroll reaching within nearBottom while scrollHeight did not shrink -> follow.
  assert.equal(
    nextReadingModeOnScroll({
      mode: 'anchor',
      scrollTop: 3680,
      scrollHeight: 4400,
      clientHeight: 700,
      lastScrollTop: 3400,
      lastScrollHeight: 4400,
      userScrolledDown: true
    }),
    'follow'
  )
  // Upward scroll leaving nearBottom -> anchor.
  assert.equal(
    nextReadingModeOnScroll({
      mode: 'follow',
      scrollTop: 3400,
      scrollHeight: 4400,
      clientHeight: 700,
      lastScrollTop: 3700,
      lastScrollHeight: 4400,
      userScrolledDown: false
    }),
    'anchor'
  )
  // Follow stays follow when layout shrinks at the bottom.
  assert.equal(
    nextReadingModeOnScroll({
      mode: 'follow',
      scrollTop: 3300,
      scrollHeight: 4000,
      clientHeight: 700,
      lastScrollTop: 3700,
      lastScrollHeight: 4400,
      userScrolledDown: false
    }),
    'follow'
  )
})

test('computeOverscrollTop stays fixed at 16px in long chats and expands only in short chats', () => {
  // Long chat where Turn 0 just measured at 40px: never inject +650px of top padding.
  assert.equal(computeOverscrollTop(700, 40, 12000, true), 16)
  // Boundary: transcript + padding just fills viewport.
  assert.equal(computeOverscrollTop(700, 40, 692, true), 16)
  // Short chat: pad so Turn 1 rests at the bottom.
  assert.equal(computeOverscrollTop(700, 120, 136, true), 572)
  // No rail or unmeasured first turn keeps 16px.
  assert.equal(computeOverscrollTop(700, 120, 136, false), 16)
  assert.equal(computeOverscrollTop(700, undefined, 136, true), 16)
})

test('pointerdown guard ignores interactive controls and waits for drag threshold on prose', () => {
  const prevElement = globalThis.Element
  class FakeElement {
    constructor(private matchesSelector: string | null) {}
    closest(selector: string) {
      return this.matchesSelector && selector.includes(this.matchesSelector) ? this : null
    }
  }
  globalThis.Element = FakeElement as unknown as typeof Element
  try {
    assert.equal(isInteractiveControl(new FakeElement('button') as unknown as EventTarget), true)
    assert.equal(isInteractiveControl(new FakeElement('a') as unknown as EventTarget), true)
    assert.equal(isInteractiveControl(new FakeElement('[role="button"]') as unknown as EventTarget), true)
    assert.equal(isInteractiveControl(new FakeElement(null) as unknown as EventTarget), false)
    assert.equal(isInteractiveControl(null), false)
  } finally {
    globalThis.Element = prevElement
  }

  assert.equal(movedPastDragThreshold(10, 10, 10, 10), false)
  assert.equal(movedPastDragThreshold(10, 10, 12, 12), false) // ~2.83px < 4px
  assert.equal(movedPastDragThreshold(10, 10, 14, 10), true) // 4px >= 4px
  assert.equal(movedPastDragThreshold(10, 10, 13, 13), true) // ~4.24px >= 4px
})
