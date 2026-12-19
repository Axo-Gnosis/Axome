import type { Turn } from '../../turns'

// Measurements are estimates until a row is mounted again (width, fonts and
// folds may have changed). Never discard the last known position on remount.
const ESTIMATE = 240
const GAP = 16 // gap-4 between turns

/** Pixel offsets relative to the first turn, independent of mounted DOM. */
export class TurnLayout {
  readonly index = new Map<string, number>()
  readonly offsets = [0]

  constructor(
    readonly turns: Pick<Turn, 'id'>[],
    heights: ReadonlyMap<string, number>
  ) {
    for (const [i, turn] of turns.entries()) {
      this.index.set(turn.id, i)
      this.offsets.push(this.offsets[i] + (heights.get(turn.id) ?? ESTIMATE) + GAP)
    }
  }

  at(y: number): number {
    let lo = 0
    let hi = this.turns.length
    while (lo + 1 < hi) {
      const mid = (lo + hi) >>> 1
      if (this.offsets[mid] <= y) lo = mid
      else hi = mid
    }
    return lo
  }

  /** Each omitted span is a margin, not an element: flex gaps and native
   * selection still see only real turns. Pins needn't fill the intervening gap. */
  rows(top: number, height: number, pins: (string | null)[], selection: [string, string] | null) {
    const extra = Math.max(160, height / 2)
    const included = new Set<number>()
    const include = (start: number, end: number) => {
      for (let i = start; i <= end && i < this.turns.length; i++) included.add(i)
    }
    include(this.at(top - extra), this.at(top + height + extra))
    for (const pin of pins) {
      const i = pin === null ? undefined : this.index.get(pin)
      if (i !== undefined) included.add(i)
    }
    if (selection) {
      const a = this.index.get(selection[0])
      const b = this.index.get(selection[1])
      // WebKit resolves a boundary at the end of a block against the next
      // visible sibling. Keep both neighbors so copying doesn't change on scroll.
      if (a !== undefined && b !== undefined) include(Math.max(0, Math.min(a, b) - 1), Math.max(a, b) + 1)
    }
    let next = 0
    return [...included]
      .sort((a, b) => a - b)
      .map((index, i) => {
        const before = this.offsets[index] - this.offsets[next]
        next = index + 1
        const after = i === included.size - 1 ? this.offsets[this.turns.length] - this.offsets[next] : 0
        return { index, before, after }
      })
  }
}
