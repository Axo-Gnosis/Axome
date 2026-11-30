<script lang="ts">
  import { tick, untrack, type Snippet } from 'svelte'
  import {
    captureReadingPosition,
    captureScrollAnchor,
    captureToggleAnchor,
    ExpansionAnchor,
    restoreReadingPosition,
    restoreScrollAnchor,
    type ScrollAnchor,
    type TranscriptScrollState
  } from './scrollAnchor'
  import { IconButton } from '$lib/components/ui/button'
  import type { Turn } from '$lib/features/chat/turns'
  import { getChatKeys } from '$lib/features/chat/keymap/router.svelte'
  import { setTranscriptNav, type TranscriptNav } from '$lib/features/chat/keymap/nav.svelte'
  import { ArrowDown02Icon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import TurnRail from './TurnRail.svelte'

  let {
    nav,
    turns = [],
    children,
    footer,
    onAskVisibility,
    scrollState = { reading: null }
  }: {
    /** Keyboard position in this transcript; its owner also wires the composer it exits to. */
    nav: TranscriptNav
    turns?: Turn[]
    children?: Snippet
    footer?: Snippet
    onAskVisibility?: (visibleCallIds: string[]) => void
    /** Optional bookmark belonging to the mounted transcript's tab, not its DOM. */
    scrollState?: TranscriptScrollState
  } = $props()

  const keys = getChatKeys()
  // svelte-ignore state_referenced_locally
  setTranscriptNav(nav)

  let viewport: HTMLDivElement | undefined
  let transcript: HTMLDivElement | undefined
  let restoredReading = untrack(() => scrollState.reading)
  let atBottom = $state(restoredReading === null)
  let activeTurnId = $state<string | null>(null)
  let viewportWidth = $state(0)
  let viewportHeight = $state(0)
  const showRail = $derived(turns.length > 0 && viewportWidth >= 560 && viewportHeight >= 160)
  // While moving with the keyboard the rail follows the highlight, not the scroll position.
  const railTurnId = $derived.by(() => {
    if (!nav.visible || nav.active === null) return activeTurnId
    return nav.activeElement()?.closest<HTMLElement>('[data-turn-id]')?.dataset.turnId ?? activeTurnId
  })
  // Holds justify-end's top offset during disclosures on short chats so expanding pushes down, not up.
  let lockedSpacer = $state<number | null>(restoredReading?.spacer ?? null)
  // Overscroll headroom so Turn 1's end can always rest at the bottom of the viewport like an only message.
  let overscrollTop = $state(16)
  let anchor: ScrollAnchor | null = null
  const expansionAnchor = new ExpansionAnchor()
  let changing = false
  let revision = 0
  let userScrolling = false
  let dragging = false
  let scrollIdle: ReturnType<typeof setTimeout> | undefined
  // Where our own correction (or browser clamping it absorbed) left scrollTop; scroll events landing elsewhere are navigation.
  let settledTop = Number.NaN

  function nearBottom(scroller: HTMLElement): boolean {
    return scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= 32
  }

  function endUserScroll() {
    clearTimeout(scrollIdle)
    userScrolling = false
    dragging = false
    if (viewport?.isConnected) settledTop = viewport.scrollTop
  }

  /**
   * Whether a wheel will move this viewport. Wheels it can't act on (sideways, down while already following,
   * or taken by a nested scroller) must not pause following, or the held-back growth lands as a jump later.
   */
  function wheelScrolls(event: WheelEvent, scroller: HTMLElement): boolean {
    const dy = event.deltaY
    if (Math.abs(dy) <= Math.abs(event.deltaX) || (dy > 0 && atBottom)) return false
    for (let el = event.target as Element | null; el && el !== scroller; el = el.parentElement) {
      if (el.scrollHeight <= el.clientHeight + 1 || !/auto|scroll/.test(getComputedStyle(el).overflowY)) continue
      if (dy < 0 ? el.scrollTop > 0 : el.scrollTop + el.clientHeight < el.scrollHeight - 1) return false
    }
    return true
  }

  function beginUserScroll() {
    userScrolling = true
    revision++
    clearTimeout(scrollIdle)
    if (!dragging) scrollIdle = setTimeout(endUserScroll, 250)
  }

  function syncOverscroll(): boolean {
    if (!viewport?.isConnected || !transcript?.isConnected) return false
    const firstTurn = turns.length ? transcript.querySelector<HTMLElement>('[data-turn-id]') : null
    const next = firstTurn ? Math.max(16, Math.ceil(viewport.clientHeight - 8 - firstTurn.offsetHeight)) : 16
    if (next === overscrollTop) return false
    overscrollTop = next
    return true
  }

  function syncActiveTurn() {
    if (!turns.length || !viewport?.isConnected || !transcript?.isConnected) {
      activeTurnId = null
      return
    }
    if (atBottom || nearBottom(viewport)) {
      activeTurnId = turns.at(-1)!.id
      return
    }
    // View is bottom-up oriented: the active turn is the last one entering above the bottom edge.
    const threshold = viewport.getBoundingClientRect().bottom - 24
    let next = turns[0].id
    for (const el of transcript.querySelectorAll<HTMLElement>('[data-turn-id]')) {
      const id = el.dataset.turnId
      if (!id) continue
      if (el.getBoundingClientRect().top <= threshold) next = id
      else break
    }
    if (next !== activeTurnId) activeTurnId = next
  }

  function updateAtBottom() {
    if (!viewport?.isConnected || changing) return
    const maxTop = Math.max(0, viewport.scrollHeight - viewport.clientHeight)
    // Our corrections and the clamps they absorbed land on settledTop (or the new maxTop when content shrinks);
    // anything else is navigation (wheel, scrollbar, keys, in-page links, focus scrolling).
    if (
      !userScrolling &&
      (Math.abs(viewport.scrollTop - settledTop) < 1 ||
        (settledTop > maxTop && Math.abs(viewport.scrollTop - maxTop) < 1))
    ) {
      settledTop = viewport.scrollTop
      syncActiveTurn()
      return
    }
    atBottom = nearBottom(viewport)
    anchor = atBottom || !transcript ? null : captureScrollAnchor(viewport, transcript)
    rememberReading()
    expansionAnchor.reset()
    beginUserScroll()
    syncActiveTurn()
  }

  function rememberReading() {
    restoredReading = null
    if (atBottom) scrollState.reading = null
    else if (viewport?.isConnected) scrollState.reading = captureReadingPosition(viewport, anchor, lockedSpacer)
  }

  // Layout changes are not user scrolling. Ignore the scroll event caused by our correction.
  function restorePosition() {
    if (!viewport?.isConnected || userScrolling) return
    if (anchor) restoreScrollAnchor(viewport, anchor)
    else if (atBottom) viewport.scrollTop = viewport.scrollHeight
    // Reapply while markdown and other asynchronous content fill in after remount, until the user moves.
    else if (restoredReading && transcript) restoreReadingPosition(viewport, transcript, restoredReading)
    settledTop = viewport.scrollTop
  }

  function finishPreserveScroll(scroller: HTMLElement, content: HTMLElement, current: number) {
    if (current !== revision || viewport !== scroller || transcript !== content || userScrolling) return
    restorePosition()
    // The toggle held its header; if that left the view resting at the bottom, keep following new output.
    if (lockedSpacer !== null) {
      if (scroller.scrollHeight <= scroller.clientHeight + 0.5) {
        lockedSpacer = null
        anchor = null
        atBottom = true
        expansionAnchor.reset()
      }
    } else if (nearBottom(scroller)) {
      anchor = null
      atBottom = true
      expansionAnchor.reset()
    }
    rememberReading()
  }

  /** Toggling changes layout, not reading position. Reuse the bulk anchor until the user scrolls. */
  export async function preserveScroll(change: () => void, stepId?: string): Promise<void> {
    if (!viewport?.isConnected || !transcript?.isConnected) {
      change()
      return
    }
    const scroller = viewport
    const content = transcript
    const target = stepId ? transcript.querySelector<HTMLElement>(`[data-view-id="${CSS.escape(stepId)}"]`) : null
    endUserScroll()
    if (lockedSpacer === null) {
      const first = transcript.firstElementChild as HTMLElement | null
      if (first) {
        const basePad = parseFloat(getComputedStyle(transcript).paddingTop) || 0
        const marginTop = parseFloat(getComputedStyle(first).marginTop) || 0
        const offset = first.getBoundingClientRect().top - transcript.getBoundingClientRect().top - marginTop
        if (offset > basePad + 0.5) lockedSpacer = offset
      }
    }
    if (target) {
      anchor = captureToggleAnchor(viewport, target)
      expansionAnchor.reset()
    } else {
      anchor = expansionAnchor.capture(viewport, transcript)
    }
    atBottom = false
    rememberReading()
    changing = true
    const current = ++revision
    let animations: Animation[] = []
    try {
      change()
      await tick()
      if (current === revision && viewport === scroller && transcript === content) {
        restorePosition()
        animations = Array.from(scroller.querySelectorAll('[data-disclose]'))
          .flatMap((el) => el.getAnimations?.() ?? [])
          .filter((animation) => Number.isFinite(animation.effect?.getComputedTiming().endTime))
        if (!animations.length) {
          finishPreserveScroll(scroller, content, current)
        }
      }
    } finally {
      if (current === revision) changing = false
    }
    if (animations.length) {
      await Promise.allSettled(animations.map((animation) => animation.finished))
      finishPreserveScroll(scroller, content, current)
    }
  }

  export function scrollToBottom(): void {
    endUserScroll()
    expansionAnchor.reset()
    lockedSpacer = null
    anchor = null
    atBottom = true
    rememberReading()
    if (viewport) restorePosition()
    syncActiveTurn()
  }

  function scrollToTurn(turnId: string): void {
    if (!viewport?.isConnected || !transcript?.isConnected) return
    const target = transcript.querySelector<HTMLElement>(`[data-turn-id="${CSS.escape(turnId)}"]`)
    if (!target) return
    const delta = target.getBoundingClientRect().bottom - (viewport.getBoundingClientRect().bottom - 8)
    const maxTop = Math.max(0, viewport.scrollHeight - viewport.clientHeight)
    const top = Math.max(0, Math.min(maxTop, viewport.scrollTop + delta))
    releaseBottom()
    activeTurnId = turnId
    viewport.scrollTo({ top, behavior: 'smooth' })
  }

  /** A deliberate move away from the bottom: stop following new output and drop held anchors. */
  function releaseBottom(): void {
    expansionAnchor.reset()
    lockedSpacer = null
    anchor = null
    atBottom = false
    beginUserScroll()
  }

  /**
   * Brings a navigation stop into view. A turn moves exactly as clicking its rail dot does; anything
   * else scrolls the least it takes: its top when it is taller than the view or above it, else its
   * bottom. Only the transcript scrolls; nothing around it moves.
   */
  function reveal(element: HTMLElement): void {
    // A stop that just rendered at the bottom of a following view is measured after following catches up,
    // so revealing it doesn't release the bottom.
    if (atBottom) restorePosition()
    if (element.dataset.turnId) return scrollToTurn(element.dataset.turnId)
    if (!viewport?.isConnected) return
    const margin = 12
    const view = viewport.getBoundingClientRect()
    const box = element.getBoundingClientRect()
    const delta =
      box.top < view.top + margin || box.height > view.height - 2 * margin
        ? box.top - (view.top + margin)
        : box.bottom > view.bottom - margin
          ? box.bottom - (view.bottom - margin)
          : 0
    if (Math.abs(delta) < 1) return
    releaseBottom()
    viewport.scrollBy({ top: delta, behavior: 'instant' })
    updateAtBottom()
  }

  /** Scroll to the block whose `data-view-id` is `viewId`; the caller opens it first. */
  export function jumpToView(viewId: string): void {
    const scroller = viewport
    const content = transcript
    if (!scroller?.isConnected || !content?.isConnected) return
    const find = () => content.querySelector<HTMLElement>(`[data-view-id="${CSS.escape(viewId)}"]`)
    const target = find()
    if (!target) return
    changing = false
    releaseBottom()
    const current = revision
    void tick().then(() => {
      if (current !== revision || viewport !== scroller || find() !== target) return
      const delta = target.getBoundingClientRect().top - scroller.getBoundingClientRect().top
      const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches
      scroller.scrollTo({ top: scroller.scrollTop + delta, behavior: reducedMotion ? 'instant' : 'smooth' })
      updateAtBottom()
    })
  }

  function observeAsks(content: HTMLDivElement) {
    if (!onAskVisibility) return
    const scroller = content.parentElement?.parentElement
    if (!scroller) return
    let rows: HTMLElement[] = []
    let reported: string[] = []
    const visible = new Set<Element>()
    const measured = new Set<Element>()
    // A row the observer hasn't measured yet counts as visible: a new ask lands at the bottom before following
    // scrolls to it, and reporting it hidden for that frame flashes the composer's jump note, resizing the view.
    function report() {
      const next = rows
        .filter((node) => visible.has(node) || !measured.has(node))
        .map((node) => node.dataset.askCallId!)
      if (next.length === reported.length && next.every((id, index) => id === reported[index])) return
      reported = next
      onAskVisibility?.(next)
    }
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (content.contains(entry.target)) measured.add(entry.target)
          if (entry.isIntersecting && content.contains(entry.target)) visible.add(entry.target)
          else visible.delete(entry.target)
        }
        report()
      },
      { root: scroller }
    )
    function reconcile() {
      const next = Array.from(content.querySelectorAll<HTMLElement>('[data-ask-call-id]'))
      const seen = new Set(next)
      const previous = new Set(rows)
      for (const node of rows) {
        if (!seen.has(node)) {
          visible.delete(node)
          measured.delete(node)
          observer.unobserve(node)
        }
      }
      for (const node of next) {
        if (!previous.has(node)) observer.observe(node)
      }
      rows = next
      report()
    }
    const mutations = new MutationObserver(reconcile)
    mutations.observe(content, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['data-ask-call-id']
    })
    reconcile()
    return () => {
      mutations.disconnect()
      observer.disconnect()
    }
  }

  $effect(() => {
    void turns
    void tick().then(() => {
      const resized = syncOverscroll()
      if (resized) void tick().then(restorePosition)
      syncActiveTurn()
    })
  })

  export function scrollPage(direction: 1 | -1): void {
    if (!viewport?.isConnected) return
    beginUserScroll()
    viewport.scrollBy({ top: direction * viewport.clientHeight * 0.9 })
    updateAtBottom()
  }

  // Watches the whole column, so a growing transcript or composer keeps a following view pinned.
  function pinToBottom(column: HTMLDivElement) {
    // Child attachments can run before the parent's bind:this assignment.
    const scroller = column.parentElement
    if (!scroller) return
    let active = true
    const events = new AbortController()
    const options = { passive: true, capture: true, signal: events.signal }
    scroller.addEventListener(
      'wheel',
      (event) => {
        if (wheelScrolls(event, scroller)) beginUserScroll()
      },
      options
    )
    scroller.addEventListener(
      'pointerdown',
      (event) => {
        // Touch panning and scrollbar dragging, not clicks on expansion buttons.
        if (event.pointerType !== 'touch' && event.target !== scroller) return
        dragging = true
        beginUserScroll()
      },
      options
    )
    const release = () => {
      if (!dragging) return
      dragging = false
      beginUserScroll()
    }
    window.addEventListener('pointerup', release, options)
    window.addEventListener('pointercancel', release, options)
    untrack(() => {
      viewportWidth = scroller.clientWidth
      viewportHeight = scroller.clientHeight
      syncOverscroll()
      restorePosition()
    })
    const observer = new ResizeObserver(() => {
      if (active && viewport === scroller) {
        viewportWidth = scroller.clientWidth
        viewportHeight = scroller.clientHeight
        const resized = syncOverscroll()
        if (resized) {
          void tick().then(() => {
            if (active && viewport === scroller) {
              restorePosition()
              syncActiveTurn()
            }
          })
        } else {
          restorePosition()
          syncActiveTurn()
        }
      }
    })
    observer.observe(column)
    observer.observe(scroller)
    return () => {
      active = false
      observer.disconnect()
      events.abort()
      endUserScroll()
      expansionAnchor.reset()
      revision++
      changing = false
      lockedSpacer = null
      anchor = null
      settledTop = Number.NaN
    }
  }
</script>

<!-- Scroller sits strictly above the composer so messages clip cleanly at its top pixel with no opaque backdrop. -->
<div data-slot="conversation" role="region" aria-label="Conversation" class="flex min-h-0 flex-1 flex-col">
  <div class="relative flex min-h-0 flex-1 flex-col">
    <div
      bind:this={viewport}
      class={cn(
        'min-h-0 flex-1 scrollbar-none overflow-y-auto px-4 [overflow-anchor:none]',
        showRail && viewportWidth < 1080 && 'pr-7'
      )}
      onscroll={updateAtBottom}
    >
      <div class="mx-auto flex min-h-full w-full max-w-5xl flex-col" {@attach pinToBottom}>
        <!-- Holds keyboard focus while moving through stops; the highlight is drawn by the stops. -->
        <div
          bind:this={transcript}
          {@attach observeAsks}
          {@attach nav.mount(reveal)}
          {@attach keys.scope(() => nav.keys)}
          tabindex="-1"
          aria-label="Transcript"
          class={cn('flex flex-1 flex-col gap-4 pt-4 pb-2 outline-none', lockedSpacer === null && 'justify-end')}
          style:padding-top={`${lockedSpacer ?? overscrollTop}px`}
        >
          {#if children}{@render children()}{/if}
        </div>
      </div>
    </div>
    {#if showRail}
      <TurnRail {turns} activeTurnId={railTurnId} onJump={scrollToTurn} />
    {/if}
  </div>

  <div class="shrink-0 px-4">
    <!-- Isolate negative layers so the scroll control's shadow stays behind the composer, not the page. -->
    <div
      class={cn(
        'before:duration-fast relative isolate mx-auto w-full max-w-5xl pb-4 before:pointer-events-none before:absolute before:inset-x-0 before:bottom-full before:-z-10 before:h-8 before:bg-linear-to-t before:from-ground before:from-20% before:to-transparent before:transition-opacity',
        atBottom && 'before:opacity-0'
      )}
    >
      {#if !atBottom}
        <IconButton
          size="md"
          tooltip="Scroll to Bottom"
          tooltipSide="top"
          onclick={scrollToBottom}
          class="absolute bottom-full left-1/2 -z-10 mb-2 -translate-x-1/2 border border-edge bg-raised shadow-popover"
        >
          <Icon icon={ArrowDown02Icon} size={14} />
        </IconButton>
      {/if}
      {#if footer}{@render footer()}{/if}
    </div>
  </div>
</div>
