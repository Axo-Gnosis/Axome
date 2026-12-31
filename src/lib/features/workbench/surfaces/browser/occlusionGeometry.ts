export interface RectLike {
  left: number
  top: number
  right: number
  bottom: number
  width: number
  height: number
}

/** True when two positive-area rects overlap by a non-zero area. */
export function rectsOverlap(a: RectLike, b: RectLike): boolean {
  if (a.width <= 0 || a.height <= 0 || b.width <= 0 || b.height <= 0) return false
  return a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}
