/** An element's offset within the scroll viewport, with surviving ancestors as fallbacks. */
export interface ScrollAnchor {
  candidates: { element: HTMLElement; offset: number }[]
}

const readingAttributes = ['data-scroll-id', 'data-view-id', 'data-turn-id'] as const

/** A reading position that can survive a transcript remount. Null means follow the latest output. */
export interface TranscriptScrollState {
  reading: ReadingPosition | null
  heights?: Map<string, number>
}

interface ReadingPosition {
  top: number
  spacer: number | null
  candidates: { attribute: (typeof readingAttributes)[number]; id: string; offset: number }[]
}

export function captureReadingPosition(
  viewport: HTMLElement,
  anchor: ScrollAnchor | null,
  spacer: number | null
): ReadingPosition {
  const candidates: ReadingPosition['candidates'] = []
  for (const { element, offset } of anchor?.candidates ?? []) {
    for (const attribute of readingAttributes) {
      const id = element.getAttribute(attribute)
      if (id) candidates.push({ attribute, id, offset })
    }
  }
  // A bulk disclosure anchor can be a nested header without its own stable id.
  // Always retain the owning turn so we can mount it before resolving that header.
  if (anchor && !candidates.some((c) => c.attribute === 'data-turn-id')) {
    const turn = anchor.candidates[0]?.element.closest<HTMLElement>('[data-turn-id]')
    if (turn?.dataset.turnId)
      candidates.push({
        attribute: 'data-turn-id',
        id: turn.dataset.turnId,
        offset: turn.getBoundingClientRect().top - viewport.getBoundingClientRect().top
      })
  }
  return { top: viewport.scrollTop, spacer, candidates }
}

export function restoreReadingPosition(viewport: HTMLElement, content: HTMLElement, position: ReadingPosition): void {
  for (const { attribute, id, offset } of position.candidates) {
    const element = content.querySelector<HTMLElement>(`[${attribute}="${CSS.escape(id)}"]`)
    if (element?.getClientRects().length) {
      offsetFromTop(viewport, element, offset)
      return
    }
  }
  viewport.scrollTop = position.top
}

export function captureScrollAnchor(viewport: HTMLElement, content: HTMLElement): ScrollAnchor | null {
  const bounds = viewport.getBoundingClientRect()
  let element: HTMLElement | null = null
  // The top sample can land in a gap between messages. Try just below it before giving up.
  for (const offset of [8, 24, 48]) {
    const hit = viewport.ownerDocument.elementFromPoint(
      bounds.left + bounds.width / 2,
      bounds.top + offset
    ) as HTMLElement | null
    if (hit && hit !== content && content.contains(hit)) {
      element = hit
      break
    }
  }
  // A fast wheel or page scroll can land above the overscan. Any surviving
  // visible turn still gives us an exact offset while the missing rows mount.
  if (!element) {
    for (const turn of content.querySelectorAll<HTMLElement>('[data-turn-id]')) {
      const rect = turn.getBoundingClientRect()
      if (rect.top >= bounds.bottom) break
      if (rect.bottom > bounds.top) return { candidates: [{ element: turn, offset: rect.top - bounds.top }] }
    }
    return null
  }
  const candidates: ScrollAnchor['candidates'] = []
  while (element && element !== content) {
    const offset = element.getBoundingClientRect().top - bounds.top
    candidates.push({ element, offset })
    element = element.parentElement
  }
  return candidates.length ? { candidates } : null
}

/** Anchor the first visible message/work section without moving its existing screen position. */
function captureExpansionAnchor(viewport: HTMLElement, content: HTMLElement): ScrollAnchor | null {
  const bounds = viewport.getBoundingClientRect()
  const blocks = content.querySelectorAll<HTMLElement>(
    '[data-slot="user-block"], :is([data-slot="agent-block"], [data-slot="turn-work"]) > [data-slot="message-response"], [data-slot="work-summary"], [data-slot="work-block"], [data-slot="background-band"]'
  )
  for (const block of blocks) {
    const rect = block.getBoundingClientRect()
    if (rect.bottom <= bounds.top || rect.top >= bounds.bottom) continue
    if (block.dataset.slot === 'work-block' && rect.top < bounds.top) {
      // Keep the reading point inside expanded work if it survives. Otherwise reveal the
      // owning work header, not a neighboring message or an ancestor far above the viewport.
      const reading = captureScrollAnchor(viewport, content)
      return {
        candidates: [
          ...(reading?.candidates.filter(({ element }) => element !== block && block.contains(element)) ?? []),
          { element: block, offset: 0 }
        ]
      }
    }
    return { candidates: [{ element: block, offset: rect.top - bounds.top }] }
  }
  return null
}

/** A layout change is not a new reading position. Keep the same anchor until explicit navigation. */
export class ExpansionAnchor {
  private anchor: ScrollAnchor | null = null

  capture(viewport: HTMLElement, content: HTMLElement): ScrollAnchor | null {
    if (!this.anchor?.candidates.some(({ element }) => element.isConnected && content.contains(element))) {
      this.anchor = captureExpansionAnchor(viewport, content)
    }
    return this.anchor
  }

  reset(): void {
    this.anchor = null
  }
}

/** A single toggle holds its header still; collapsing from deep inside output reveals that header, with ancestor fallbacks up to its turn. */
export function captureToggleAnchor(viewport: HTMLElement, target: HTMLElement): ScrollAnchor {
  const bounds = viewport.getBoundingClientRect()
  const candidates: ScrollAnchor['candidates'] = [
    {
      element: target,
      offset: Math.max(0, target.getBoundingClientRect().top - bounds.top)
    }
  ]
  let parent = target.parentElement
  while (parent && viewport.contains(parent)) {
    candidates.push({
      element: parent,
      offset: parent.getBoundingClientRect().top - bounds.top
    })
    if (parent.hasAttribute('data-turn-id')) break
    parent = parent.parentElement
  }
  return { candidates }
}

export type ReadingMode = 'follow' | 'anchor'

export interface ScrollTransitionInput {
  mode: ReadingMode
  scrollTop: number
  scrollHeight: number
  clientHeight: number
  lastScrollTop: number
  lastScrollHeight: number
  /** True when viewport scrollTop increased since the previous scroll sample (including user, focus, or anchor scrolls). */
  userScrolledDown: boolean
  nearBottomThreshold?: number
}

/** Explicit reading-mode transitions; layout shrink clamping never flips 'anchor' to 'follow'. */
export function nextReadingModeOnScroll(input: ScrollTransitionInput): ReadingMode {
  const {
    mode,
    scrollTop,
    scrollHeight,
    clientHeight,
    lastScrollTop,
    lastScrollHeight,
    userScrolledDown,
    nearBottomThreshold = 32
  } = input
  const nearBottom = scrollHeight - scrollTop - clientHeight <= nearBottomThreshold
  const shrank = Number.isFinite(lastScrollHeight) && scrollHeight < lastScrollHeight - 0.5
  const maxTop = Math.max(0, scrollHeight - clientHeight)
  const clampedToMax = Number.isFinite(lastScrollTop) && lastScrollTop > maxTop && Math.abs(scrollTop - maxTop) < 1

  if (mode === 'follow') {
    if (!nearBottom && Number.isFinite(lastScrollTop) && scrollTop < lastScrollTop - 0.5) {
      return 'anchor'
    }
    return 'follow'
  }

  if (shrank || clampedToMax) return 'anchor'
  if (userScrolledDown && nearBottom) return 'follow'
  return 'anchor'
}

/** Keep short chats padded so Turn 1 rests at the bottom; keep long chats fixed at 16px. */
export function computeOverscrollTop(
  viewportHeight: number,
  firstHeight: number | undefined,
  totalHeight: number,
  rail: boolean
): number {
  if (!rail || !firstHeight || viewportHeight <= 0) return 16
  // TurnLayout offsets[n] includes a trailing 16px gap; DOM adds 16px top + 8px bottom padding (net +8px).
  if (totalHeight + 8 >= viewportHeight) return 16
  return Math.max(16, Math.ceil(viewportHeight - 8 - firstHeight))
}

export function restoreScrollAnchor(viewport: HTMLElement, anchor: ScrollAnchor, pendingScroll = 0): boolean {
  const pending = Number.isFinite(pendingScroll) ? pendingScroll : 0
  const candidate = anchor.candidates.find(
    ({ element }) => element.isConnected && element.getClientRects().length > 0 && viewport.contains(element)
  )
  if (!candidate) return false
  offsetFromTop(viewport, candidate.element, candidate.offset - pending)
  return true
}

function offsetFromTop(viewport: HTMLElement, element: HTMLElement, offset: number): void {
  const delta = element.getBoundingClientRect().top - viewport.getBoundingClientRect().top - offset
  if (Math.abs(delta) > 0.5) viewport.scrollTop += delta
}
