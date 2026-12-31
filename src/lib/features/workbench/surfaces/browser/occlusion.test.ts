import assert from 'node:assert/strict'
import test from 'node:test'
import { rectsOverlap, type RectLike } from './occlusionGeometry'

function rect(left: number, top: number, width: number, height: number): RectLike {
  return { left, top, right: left + width, bottom: top + height, width, height }
}

test('rectsOverlap detects overlapping regions and ignores adjacent or zero-sized rects', () => {
  const browser = rect(600, 40, 600, 700)

  // Left-sidebar tooltip / dropdown does not overlap right-pane browser.
  assert.equal(rectsOverlap(rect(20, 100, 240, 300), browser), false)

  // Touching edge-to-edge without crossing is not an overlap.
  assert.equal(rectsOverlap(rect(300, 40, 300, 700), browser), false)
  assert.equal(rectsOverlap(rect(600, 0, 600, 40), browser), false)

  // Context menu or toast crossing into browser bounds overlaps.
  assert.equal(rectsOverlap(rect(550, 120, 180, 200), browser), true)
  assert.equal(rectsOverlap(rect(900, 650, 320, 80), browser), true)

  // Centered modal covering both panes overlaps.
  assert.equal(rectsOverlap(rect(350, 150, 500, 400), browser), true)

  // Zero-width or zero-height invisible elements never occlude.
  assert.equal(rectsOverlap(rect(700, 200, 0, 100), browser), false)
  assert.equal(rectsOverlap(rect(700, 200, 100, 0), browser), false)
})
