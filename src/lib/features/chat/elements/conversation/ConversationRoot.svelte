<script module lang="ts">
  export interface ConversationMetrics {
    width: number
    height: number
    chatLeft: number
    chatWidth: number
    headerHeight: number
    composerHeight: number
    scrolled: boolean
  }
</script>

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
  import { interactiveTurnIds, type ChatController } from '../../controller.svelte'
  import { TurnWindow } from './turnWindow.svelte'
  import { getChatKeys } from '$lib/features/chat/keymap/router.svelte'
  import { setTranscriptNav, type TranscriptNav } from '$lib/features/chat/keymap/nav.svelte'
  import { ArrowDown02Icon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import TurnRail from './TurnRail.svelte'
  import { setTranscriptRowMemory, type TranscriptRowMemory } from '../transcript/rowMemory.svelte'

  let {
    nav,
    turns = [],
    controller,
    row,
    tail,
    rail = true,
    header,
    children,
    footer,
    onAskVisibility,
    onMetrics,
    scrollState = { reading: null },
    rowMemory
  }: {
    /** Keyboard position in this transcript; its owner also wires the composer it exits to. */
    nav: TranscriptNav
    turns?: Turn[]
    /** Keeps turns with a pending review, question or inline edit mounted; a windowed transcript without it unmounts them when they scroll away. */
    controller?: ChatController
    row?: Snippet<[Turn, number]>
    tail?: Snippet
    /** The turn rail, and the short-chat top spacer that lets the first turn rest at the bottom as the rail expects. */
    rail?: boolean
    /** Stays above the transcript, outside the scroller; turns fade under it once scrolled. */
    header?: Snippet
    children?: Snippet
    footer?: Snippet
    onAskVisibility?: (visibleCallIds: string[]) => void
    /** Reports live pane/column geometry and scroll state (used by chat backgrounds). */
    onMetrics?: (metrics: ConversationMetrics) => void
    /** Optional bookmark belonging to the mounted transcript's tab, not its DOM. */
    scrollState?: TranscriptScrollState
    /** Open/closed row state belonging to the transcript's tab; omitted, it lasts as long as this mount. */
    rowMemory?: TranscriptRowMemory
  } = $props()

  const keys = getChatKeys()
  // svelte-ignore state_referenced_locally
  setTranscriptNav(nav)
  // svelte-ignore state_referenced_locally
  setTranscriptRowMemory(rowMemory)

  let rootEl = $state<HTMLDivElement | undefined>()
  let headerEl = $state<HTMLDivElement | undefined>()
  let columnEl = $state<HTMLDivElement | undefined>()
  let footerEl = $state<HTMLDivElement | undefined>()
  let viewport: HTMLDivElement | undefined
  let transcript: HTMLDivElement | undefined
  let lastMetrics: ConversationMetrics | null = null

  function emitMetrics(): void {
    if (!onMetrics || !rootEl || !columnEl) return
    const rootRect = rootEl.getBoundingClientRect()
    const colRect = columnEl.getBoundingClientRect()
    const width = Math.max(0, Math.round(rootRect.width))
    const height = Math.max(0, Math.round(rootRect.height))
    const chatLeft = Math.max(0, Math.round(colRect.left - rootRect.left))
    const chatWidth = Math.max(0, Math.round(colRect.width))
    const next: ConversationMetrics = {
      width,
      height,
      chatLeft,
      chatWidth,
      headerHeight: headerEl ? Math.max(0, Math.round(headerEl.getBoundingClientRect().height)) : 0,
      composerHeight: footerEl ? Math.max(0, Math.round(footerEl.getBoundingClientRect().height)) : 0,
      scrolled
    }
    if (
      lastMetrics &&
      lastMetrics.width === next.width &&
      lastMetrics.height === next.height &&
      lastMetrics.chatLeft === next.chatLeft &&
      lastMetrics.chatWidth === next.chatWidth &&
      lastMetrics.headerHeight === next.headerHeight &&
      lastMetrics.composerHeight === next.composerHeight &&
      lastMetrics.scrolled === next.scrolled
    ) {
      return
    }
    lastMetrics = next
    onMetrics(next)
  }

  $effect(() => {
    if (!onMetrics || !rootEl || !columnEl) {
      lastMetrics = null
      return
    }
    const targets = [rootEl, columnEl, headerEl, footerEl].filter((el): el is HTMLDivElement => !!el)
    const observer = new ResizeObserver(() => emitMetrics())
    for (const target of targets) observer.observe(target)
    untrack(() => emitMetrics())
    return () => {
      observer.disconnect()
      lastMetrics = null
    }
  })

  let restoredReading = untrack(() => scrollState.reading)
  const windowed = untrack(
    () =>
      new TurnWindow(
        () => turns,
        () => pinned,
        () => nav.turnId,
        scrollState
      )
  )
  const pinned = $derived(controller ? interactiveTurnIds(controller, turns) : [])
  let atBottom = $state(restoredReading === null)
  let scrolled = $state(false)
  let activeTurnId = $state<string | null>(null)
  let viewportWidth = $state(0)
  let viewportHeight = $state(0)
  const showRail = $derived(rail && turns.length > 0 && viewportWidth >= 560 && viewportHeight >= 160)

  $effect(() => {
    void scrolled
    void showRail
    if (onMetrics) emitMetrics()
  })
  // While moving with the keyboard the rail follows the highlight, not the scroll position.
  const railTurnId = $derived.by(() => {
    if (!nav.visible || nav.active === null) return activeTurnId
    return nav.turnId ?? activeTurnId
  })
  // Holds justify-end's top offset during disclosures on short chats so expanding pushes down, not up.
  let lockedSpacer = $state<number | null>(restoredReading?.spacer ?? null)
  // Overscroll headroom so Turn 1's end can always rest at the bottom of the viewport like an only message.
  let overscrollTop = $state(16)
  let anchor: ScrollAnchor | null = null
  const expansionAnchor = new ExpansionAnchor()
  let changing = false
  let preserving = false
  let revision = 0
  let userScrolling = false
  let dragging = false
  let scrollIdle: ReturnType<typeof setTimeout> | undefined
  // Where our own correction (or browser clamping it absorbed) left scrollTop; scroll events landing elsewhere are navigation.
  let settledTop = Number.NaN
  type Destination = { element: HTMLElement; edge: 'top' | 'bottom' }
  let destination: Destination | null = null

  function destinationTop(scroller: HTMLElement, { element, edge }: Destination) {
    const box = scroller.getBoundingClientRect()
    const target = element.getBoundingClientRect()
    return scroller.scrollTop + (edge === 'top' ? target.top - box.top : target.bottom - box.bottom + 8)
  }

  function syncWindow() {
    if (!viewport || !row) return
    if (atBottom) windowed.follow()
    else windowed.read(viewport.scrollTop - (lockedSpacer ?? overscrollTop))
  }

  function cancelJump() {
    destination = null
    windowed.request(null)
  }

  function alignDestination() {
    if (!viewport || !destination?.element.isConnected) return cancelJump()
    const target = destination.element
    viewport.scrollTop = destinationTop(viewport, destination)
    settledTop = viewport.scrollTop
    atBottom = nearBottom(viewport)
    // Hand off stability to an anchor on the target turn and release the jump lock immediately;
    // leaving `destination` set would snap back here whenever layout resizes or the user scrolls down.
    anchor = atBottom || !transcript ? null : captureToggleAnchor(viewport, target)
    cancelJump()
    rememberReading()
    syncWindow()
    syncActiveTurn()
  }

  function compensateLayout(scroller: HTMLElement): boolean {
    if (viewport !== scroller || destination) return false
    const pending = userScrolling && Number.isFinite(settledTop) ? scroller.scrollTop - settledTop : 0
    if (anchor) restoreScrollAnchor(scroller, anchor, pending)
    else if (atBottom && !userScrolling) scroller.scrollTop = scroller.scrollHeight
    else return false
    settledTop = scroller.scrollTop - pending
    return true
  }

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
    preserving = false
    userScrolling = true
    revision++
    clearTimeout(scrollIdle)
    if (!dragging)
      scrollIdle = setTimeout(() => {
        endUserScroll()
        alignDestination()
      }, 250)
  }

  function syncOverscroll(): boolean {
    if (!viewport?.isConnected || !transcript?.isConnected) return false
    const firstHeight = windowed.firstHeight
    const next = firstHeight && rail ? Math.max(16, Math.ceil(viewport.clientHeight - 8 - firstHeight)) : 16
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
    if (!viewport?.isConnected) return
    scrolled = viewport.scrollTop > 0
    if (changing) return
    if (preserving) {
      settledTop = viewport.scrollTop
      return
    }
    const maxTop = Math.max(0, viewport.scrollHeight - viewport.clientHeight)
    // Our corrections and the clamps they absorbed land on settledTop (or the new maxTop when content shrinks);
    // anything else is navigation (wheel, scrollbar, keys, in-page links, focus scrolling).
    if (
      !Number.isFinite(settledTop) ||
      Math.abs(viewport.scrollTop - settledTop) < 1 ||
      (!userScrolling && settledTop > maxTop && Math.abs(viewport.scrollTop - maxTop) < 1)
    ) {
      settledTop = viewport.scrollTop
      syncWindow()
      syncActiveTurn()
      return
    }
    // Native focus and in-page links can move the viewport without a wheel or pointer.
    if (!userScrolling && destination) cancelJump()
    settledTop = viewport.scrollTop
    atBottom = nearBottom(viewport)
    syncWindow()
    anchor = atBottom || !transcript ? null : captureScrollAnchor(viewport, transcript)
    rememberReading()
    expansionAnchor.reset()
    beginUserScroll()
    syncActiveTurn()
    // A scrollbar drag can land entirely in an estimated gap. Resolve its
    // bookmark as soon as the destination rows have mounted.
    if (!anchor && !atBottom)
      void tick().then(() => {
        if (!viewport || !transcript || anchor || atBottom) return
        anchor = captureScrollAnchor(viewport, transcript)
        rememberReading()
        syncActiveTurn()
      })
  }

  function rememberReading() {
    restoredReading = null
    if (atBottom) scrollState.reading = null
    else if (viewport?.isConnected) scrollState.reading = captureReadingPosition(viewport, anchor, lockedSpacer)
  }

  // Layout changes are not user scrolling. Ignore the scroll event caused by our correction.
  function restorePosition() {
    if (!viewport?.isConnected || userScrolling) return
    if (destination?.element.isConnected) return alignDestination()
    if (anchor) restoreScrollAnchor(viewport, anchor)
    else if (atBottom) viewport.scrollTop = viewport.scrollHeight
    // Reapply while markdown and other asynchronous content fill in after remount, until the user moves.
    else if (restoredReading && transcript) restoreReadingPosition(viewport, transcript, restoredReading)
    settledTop = viewport.scrollTop
    syncWindow()
  }

  function finishPreserveScroll(scroller: HTMLElement, content: HTMLElement, current: number) {
    if (current === revision) preserving = false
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
    cancelJump()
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
    preserving = true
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
    preserving = false
    cancelJump()
    windowed.follow()
    endUserScroll()
    expansionAnchor.reset()
    lockedSpacer = null
    anchor = null
    atBottom = true
    rememberReading()
    if (viewport) restorePosition()
    // The old window can clamp scrollTop while the final rows mount or measure.
    void tick().then(() => {
      if (!atBottom || userScrolling) return
      restorePosition()
      requestAnimationFrame(() => {
        if (atBottom && !userScrolling) restorePosition()
      })
    })
    syncActiveTurn()
  }

  // A rail jump aligns the end of its turn; a sidebar jump aligns the opened
  // step. Keep the target mounted through the smooth scroll, then correct for
  // any estimates replaced on the way there.
  async function scrollToTurn(turnId: string, viewId?: string) {
    if (!viewport?.isConnected || !transcript?.isConnected) return
    changing = false
    preserving = false
    windowed.request(turnId)
    const current = ++revision
    await tick()
    if (current !== revision || !transcript || !viewport) return
    const selector = viewId ? `[data-view-id="${CSS.escape(viewId)}"]` : `[data-turn-id="${CSS.escape(turnId)}"]`
    const element = transcript.querySelector<HTMLElement>(selector)
    if (!element) return cancelJump()
    activeTurnId = turnId
    releaseBottom()
    destination = { element, edge: viewId ? 'top' : 'bottom' }
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    if (reduced) {
      endUserScroll()
      alignDestination()
    } else {
      viewport.scrollTo({ top: destinationTop(viewport, destination), behavior: 'smooth' })
    }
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
    if (element.dataset.turnId) {
      void scrollToTurn(element.dataset.turnId)
      return
    }
    cancelJump()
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

  /** Reveal a step after its owner and the newly opened disclosure have mounted. */
  export function jumpToView(turnId: string, viewId: string) {
    void scrollToTurn(turnId, viewId)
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
    cancelJump()
    beginUserScroll()
    viewport.scrollBy({ top: direction * viewport.clientHeight * 0.9 })
    updateAtBottom()
  }

  // Shift+Tab from the composer, the scroll control or the rail lands on the last focusable row in
  // DOM order. Mount the last turn first, or a view scrolled back skips every turn below its window.
  function enterFromBelow(region: HTMLDivElement) {
    const events = new AbortController()
    region.addEventListener(
      'keydown',
      (event) => {
        if (event.key !== 'Tab' || !event.shiftKey || event.defaultPrevented) return
        if (transcript && !transcript.contains(event.target as Node)) windowed.prepare(null, -1)
      },
      { signal: events.signal }
    )
    return () => events.abort()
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
      'scrollend',
      () => {
        if (destination && userScrolling && !dragging) {
          endUserScroll()
          alignDestination()
        }
      },
      { signal: events.signal }
    )
    scroller.addEventListener(
      'wheel',
      (event) => {
        if (wheelScrolls(event, scroller)) {
          cancelJump()
          beginUserScroll()
        }
      },
      options
    )
    scroller.addEventListener(
      'pointerdown',
      (event) => {
        // Touch panning and scrollbar dragging, not clicks on expansion buttons.
        cancelJump()
        if (event.pointerType !== 'touch' && event.target !== scroller) return
        dragging = true
        beginUserScroll()
      },
      options
    )
    scroller.addEventListener(
      'keydown',
      (event) => {
        if (
          event.defaultPrevented ||
          !['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '].includes(event.key)
        )
          return
        const target = event.target as HTMLElement | null
        if (target?.closest('input, textarea, [contenteditable]')) return
        preserving = false
        cancelJump()
      },
      { capture: true, signal: events.signal }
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
      windowed.resize(viewportHeight)
      syncOverscroll()
      restorePosition()
      if (!Number.isFinite(settledTop)) settledTop = scroller.scrollTop
    })
    const stop = windowed.observe(
      scroller,
      column,
      () => {
        // Keep the reading point still *before paint*, even as an overscan row
        // replaces an estimate mid-wheel. Never undo a pending input event.
        compensateLayout(scroller)
      },
      () => {
        if (!active || viewport !== scroller) return
        viewportWidth = scroller.clientWidth
        viewportHeight = scroller.clientHeight
        windowed.resize(viewportHeight)
        // Wait for Svelte to flush newly committed TurnWindow margins to the DOM before
        // compensating scrollTop (even during userScrolling) and re-syncing the window.
        void tick().then(() => {
          if (!active || viewport !== scroller) return
          if (destination?.element.isConnected) {
            if (!userScrolling) alignDestination()
          } else if (!compensateLayout(scroller)) {
            restorePosition()
          }
          syncWindow()
          const overscrollChanged = syncOverscroll()
          if (overscrollChanged) {
            void tick().then(() => {
              if (!active || viewport !== scroller) return
              if (!compensateLayout(scroller)) restorePosition()
              syncWindow()
              syncActiveTurn()
            })
          } else {
            syncActiveTurn()
          }
        })
      }
    )
    return () => {
      active = false
      stop()
      events.abort()
      endUserScroll()
      expansionAnchor.reset()
      revision++
      changing = false
      preserving = false
      lockedSpacer = null
      anchor = null
      settledTop = Number.NaN
    }
  }
</script>

<!-- Scroller sits strictly above the composer so messages clip cleanly at its top pixel with no opaque backdrop. -->
<div
  bind:this={rootEl}
  data-slot="conversation"
  role="region"
  aria-label="Conversation"
  class="flex min-h-0 flex-1 flex-col"
  {@attach enterFromBelow}
>
  {#if header}
    <!-- Spans the pane, not the transcript column: the header names the whole view. -->
    <div bind:this={headerEl} class="shrink-0 px-2">
      <div class="relative z-10">
        {@render header()}
      </div>
    </div>
  {/if}
  <div class="relative flex min-h-0 flex-1 flex-col">
    <div
      bind:this={viewport}
      class={cn(
        'conversation-scroll-mask min-h-0 flex-1 scrollbar-none overflow-y-auto px-4 [overflow-anchor:none]',
        showRail && viewportWidth < 1080 && 'pr-7'
      )}
      style:--conversation-fade-top={scrolled ? 0 : 1}
      style:--conversation-fade-bottom={atBottom ? 1 : 0}
      onscroll={updateAtBottom}
    >
      <div bind:this={columnEl} class="mx-auto flex min-h-full w-full max-w-5xl flex-col" {@attach pinToBottom}>
        <!-- Holds keyboard focus while moving through stops; the highlight is drawn by the stops. -->
        <div
          bind:this={transcript}
          {@attach observeAsks}
          {@attach nav.mount(reveal, windowed.prepare)}
          {@attach keys.scope(() => nav.keys)}
          tabindex="-1"
          aria-label="Transcript"
          class={cn('flex flex-1 flex-col gap-4 pt-4 pb-2 outline-none', lockedSpacer === null && 'justify-end')}
          style:padding-top={`${lockedSpacer ?? overscrollTop}px`}
        >
          {#if children}{@render children()}{/if}
          {#if row}
            {#each windowed.rows as item (turns[item.index].id)}
              {@const turn = turns[item.index]}
              <div
                data-turn-id={turn.id}
                {@attach nav.stop('turn:' + turn.id)}
                {@attach windowed.measure}
                class="flex min-w-0 shrink-0 flex-col gap-4"
                style:margin-top={item.before + 'px'}
                style:margin-bottom={item.after + 'px'}
              >
                {@render row(turn, item.index)}
              </div>
            {/each}
          {/if}
          {#if tail}{@render tail()}{/if}
        </div>
      </div>
    </div>
    {#if showRail}
      <TurnRail {turns} activeTurnId={railTurnId} onJump={scrollToTurn} />
    {/if}
  </div>

  <div bind:this={footerEl} class="shrink-0 px-4">
    <!-- Isolate negative layers so the scroll control's shadow stays behind the composer, not the page. -->
    <div class="relative isolate mx-auto w-full max-w-5xl pb-4">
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
