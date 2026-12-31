import { flushSync } from 'svelte'
import { isInteractiveControl } from '$lib/utils/dom'
import type { Turn } from '../../turns'
import type { TranscriptScrollState } from './scrollAnchor'
import { TurnLayout } from './turnLayout'

const POINTER_DRAG_THRESHOLD = 4

export { isInteractiveControl }

export function movedPastDragThreshold(startX: number, startY: number, x: number, y: number): boolean {
  return Math.hypot(x - startX, y - startY) >= POINTER_DRAG_THRESHOLD
}

function turnId(node: Node | null): string | null {
  const el = node instanceof Element ? node : node?.parentElement
  return el?.closest<HTMLElement>('[data-turn-id]')?.dataset.turnId ?? null
}

/** A viewport and its exceptions. Only the measured heights survive a tab switch. */
export class TurnWindow {
  readonly #heights: Map<string, number>
  #version = $state(0)
  #dirty = false
  #layout = $derived.by(() => {
    void this.#version
    return new TurnLayout(this.turns(), this.#heights)
  })
  #top = $state<number | null>(null)
  #height = $state(640)
  #requested = $state<string | null>(null)
  #focus = $state<string | null>(null)
  #selection = $state.raw<[string, string] | null>(null)
  #pointer = $state<string | null>(null)
  #observer?: ResizeObserver
  #mounted = new Set<HTMLElement>()

  constructor(
    private turns: () => Turn[],
    /** Turns that must stay mounted whatever the scroll position (interactive rows). */
    private pins: () => string[],
    private active: () => string | null,
    state: TranscriptScrollState
  ) {
    this.#heights = state.heights ??= new Map()
    if (state.reading) {
      const turn = state.reading.candidates.find((c) => c.attribute === 'data-turn-id')
      const index = turn && this.#layout.index.get(turn.id)
      // The raw scrollTop includes the top spacer; window offsets start below it.
      this.#top =
        index === undefined || !turn
          ? Math.max(0, state.reading.top - (state.reading.spacer ?? 16))
          : this.#layout.offsets[index] - turn.offset
    }
  }

  readonly rows = $derived.by(() => {
    const layout = this.#layout
    const top = this.#top ?? layout.offsets[layout.turns.length] - this.#height
    const pins = [...this.pins(), this.#requested, this.#focus, this.active()]
    let selection = this.#selection
    if (this.#pointer && layout.turns.length) {
      const start = layout.index.get(this.#pointer)
      if (start !== undefined)
        selection = [
          layout.turns[Math.min(start, layout.at(top))].id,
          layout.turns[Math.max(start, layout.at(top + this.#height))].id
        ]
    }
    return layout.rows(top, this.#height, pins, selection)
  })

  get firstHeight() {
    void this.#version
    return this.#heights.get(this.turns()[0]?.id)
  }

  get totalHeight() {
    void this.#version
    return this.#layout.offsets[this.#layout.turns.length] ?? 0
  }

  follow() {
    this.#top = null
  }
  resize(height: number) {
    if (height > 0) this.#height = height
  }
  // A scroll event can arrive between measurement and the queued frame.
  // Always resolve corrected coordinates against the corresponding heights.
  #commitMeasurements() {
    if (!this.#dirty) return
    this.#dirty = false
    this.#version++
  }
  read(top: number) {
    this.#commitMeasurements()
    this.#top = top
  }
  request(id: string | null) {
    this.#requested = id
  }

  /** Keyboard actions are synchronous: attach a missing neighbor before
   * looking up its stops. Keep native focus in the original transcript. */
  prepare = (from: string | null, direction: -1 | 1) => {
    const layout = this.#layout
    const current = from === null ? undefined : layout.index.get(from)
    const next = current === undefined ? (direction === 1 ? 0 : layout.turns.length - 1) : current + direction
    const id = layout.turns[next]?.id
    if (!id || this.rows.some((row) => row.index === next)) return
    flushSync(() => {
      this.request(id)
    })
  }

  measure = (element: HTMLElement) => {
    this.#mounted.add(element)
    this.#observer?.observe(element)
    return () => {
      this.#observer?.unobserve(element)
      this.#mounted.delete(element)
    }
  }

  observe(scroller: HTMLElement, content: HTMLElement, correct: () => void, resized: () => void) {
    // Applying new margins inside the observer resizes its observed ancestors.
    // Coalesce the batch before the next frame instead of re-entering layout.
    let frame = 0
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const node = entry.target as HTMLElement
        const id = node.dataset.turnId
        const height = entry.contentRect.height
        if (!id || !this.#mounted.has(node) || !height || this.#heights.get(id) === height) continue
        this.#heights.set(id, height)
        this.#dirty = true
      }
      correct()
      if (!frame)
        frame = requestAnimationFrame(() => {
          frame = 0
          this.#commitMeasurements()
          resized()
        })
    })
    this.#observer = observer
    observer.observe(scroller)
    observer.observe(content)
    for (const el of this.#mounted) observer.observe(el)
    const events = new AbortController()
    this.#trackInteraction(content, events.signal)
    return () => {
      cancelAnimationFrame(frame)
      events.abort()
      observer.disconnect()
      this.#observer = undefined
    }
  }

  #trackInteraction(content: HTMLElement, signal: AbortSignal) {
    const doc = content.ownerDocument
    const within = (node: Node | null) => (content.contains(node) ? turnId(node) : null)
    const select = () => {
      const selection = doc.getSelection()
      const range = selection?.rangeCount && !selection.isCollapsed ? selection.getRangeAt(0) : null
      if (!range?.intersectsNode(content)) {
        this.#selection = null
        return
      }
      // Selection can start or finish outside the transcript (including Select All).
      const a = within(range.startContainer) ?? this.turns()[0]?.id
      const b = within(range.endContainer) ?? this.turns().at(-1)?.id
      if (a && b) {
        if (this.#selection?.[0] !== a || this.#selection[1] !== b) this.#selection = [a, b]
      } else this.#selection = null
    }
    doc.addEventListener('selectionchange', select, { signal })
    let pendingPointer: { id: string; x: number; y: number; pointerId: number } | null = null
    const stopTrackingMove = () => {
      if (!pendingPointer) return
      pendingPointer = null
      doc.removeEventListener('pointermove', onPointerMove)
    }
    const onPointerMove = (e: PointerEvent) => {
      if (!pendingPointer || e.pointerId !== pendingPointer.pointerId) return
      if (e.buttons === 0) {
        stopTrackingMove()
        return
      }
      if (movedPastDragThreshold(pendingPointer.x, pendingPointer.y, e.clientX, e.clientY)) {
        this.#pointer = pendingPointer.id
        stopTrackingMove()
      }
    }
    content.addEventListener(
      'pointerdown',
      (e) => {
        if (e.button !== 0 || e.pointerType !== 'mouse' || isInteractiveControl(e.target)) return
        const id = turnId(e.target as Node)
        if (!id) {
          stopTrackingMove()
          return
        }
        const hadPending = pendingPointer !== null
        pendingPointer = { id, x: e.clientX, y: e.clientY, pointerId: e.pointerId }
        if (!hadPending) doc.addEventListener('pointermove', onPointerMove, { signal })
      },
      { signal }
    )
    const release = () => {
      stopTrackingMove()
      if (!this.#pointer) return
      this.#pointer = null
      select()
    }
    doc.addEventListener('pointerup', release, { signal })
    doc.addEventListener('pointercancel', release, { signal })
    doc.defaultView?.addEventListener('blur', release, { signal })
    content.addEventListener(
      'keydown',
      (event) => {
        if (event.key !== 'Tab' || event.defaultPrevented) return
        const current = within(event.target as Node)
        if (current) this.prepare(current, event.shiftKey ? -1 : 1)
      },
      { signal }
    )
    content.addEventListener(
      'focusin',
      (e) => {
        const next = within(e.target as Node)
        if (next !== this.#focus) {
          this.#commitMeasurements()
          this.#focus = next
        }
      },
      { signal }
    )
    content.addEventListener(
      'focusout',
      (e) => {
        const next = within(e.relatedTarget as Node | null)
        if (next !== this.#focus) {
          this.#commitMeasurements()
          this.#focus = next
        }
      },
      { signal }
    )
  }
}
