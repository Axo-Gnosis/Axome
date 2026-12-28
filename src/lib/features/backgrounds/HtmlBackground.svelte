<!--
  @component
  HtmlBackground — renders a user-authored `.html` background inside a sandboxed
  `srcdoc` iframe with strict CSP and pushes live theme, layout, and chat state over `postMessage`.
  Double-buffers iframes so a newly loaded background stays hidden until its first paint
  (`axome:ready`) and crossfades smoothly over the previous one without a white flash.
-->

<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { getDerivedTheme } from '$lib/features/theme/state.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { cn } from '$lib/utils/cn'
  import {
    EMPTY_BACKGROUND_LAYOUT_INPUT,
    toBridgeState,
    wrapBackgroundHtml,
    type BackgroundLayoutInput,
    type BackgroundPhase
  } from './sandbox'
  import {
    armBackgroundBootGuard,
    clearBackgroundBootGuard,
    clearBackgroundError,
    getBackgroundVersion,
    getCachedBackgroundHtml,
    readBackgroundHtml,
    reportBackgroundError
  } from './state.svelte'

  const CROSSFADE_MS = 200

  interface BackgroundLayer {
    token: number
    id: string
    key: string
    srcdoc: string
    ready: boolean
    pointerSubscribed: boolean
  }

  let {
    id,
    active = false,
    working = false,
    phase = 'empty',
    turnCount = 0,
    scrolled = false,
    mode = null,
    layout = EMPTY_BACKGROUND_LAYOUT_INPUT,
    pointerTarget = null,
    class: className
  }: {
    id: string
    active?: boolean
    working?: boolean
    phase?: BackgroundPhase
    turnCount?: number
    scrolled?: boolean
    mode?: string | null
    layout?: BackgroundLayoutInput
    /** Container element whose pointer events are observed when a background opts in via `window.axome.onPointer`. */
    pointerTarget?: HTMLElement | null
    class?: string
  } = $props()

  interface PointerPayload {
    type: 'pointermove' | 'pointerdown' | 'pointerup' | 'pointercancel' | 'pointerleave'
    x: number
    y: number
    inside: boolean
    buttons: number
    pointerId: number
    pointerType: string
  }

  let layers = $state<BackgroundLayer[]>([])
  const iframes = new Map<number, HTMLIFrameElement>()
  let nextToken = 0
  let pruneTimer: ReturnType<typeof setTimeout> | null = null
  let armedLayer: { token: number; id: string } | null = null
  let pointerFrame = 0
  let pendingMove: PointerPayload | null = null
  let reducedMotion = $state(
    typeof window !== 'undefined' ? window.matchMedia('(prefers-reduced-motion: reduce)').matches : false
  )

  const polarity = $derived(getDerivedTheme().polarity)
  const hasPointerSubscriber = $derived(layers.some((layer) => layer.pointerSubscribed))

  function clearPruneTimer(): void {
    if (pruneTimer !== null) {
      clearTimeout(pruneTimer)
      pruneTimer = null
    }
  }

  function clearArmed(token?: number): void {
    if (!armedLayer) return
    if (token !== undefined && armedLayer.token !== token) return
    const { id: armedId } = armedLayer
    armedLayer = null
    clearBackgroundBootGuard(armedId)
  }

  function schedulePrune(readyToken: number): void {
    clearPruneTimer()
    if (!layers.some((layer) => layer.token < readyToken)) return
    if (reducedMotion) {
      layers = layers.filter((layer) => layer.token >= readyToken)
      return
    }
    pruneTimer = setTimeout(() => {
      pruneTimer = null
      layers = layers.filter((layer) => layer.token >= readyToken)
    }, CROSSFADE_MS + 40)
  }

  onMount(() => {
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)')
    reducedMotion = mq.matches
    const onMotion = (event: MediaQueryListEvent) => {
      reducedMotion = event.matches
    }
    mq.addEventListener('change', onMotion)
    return () => {
      mq.removeEventListener('change', onMotion)
      clearPruneTimer()
      clearArmed()
    }
  })

  function dispatchPointer(payload: PointerPayload): void {
    for (const layer of layers) {
      if (!layer.pointerSubscribed) continue
      const win = iframes.get(layer.token)?.contentWindow
      if (!win) continue
      win.postMessage(
        {
          type: 'axome:pointer',
          event: payload.type,
          x: payload.x,
          y: payload.y,
          inside: payload.inside,
          buttons: payload.buttons,
          pointerId: payload.pointerId,
          pointerType: payload.pointerType
        },
        '*'
      )
    }
  }

  function flushPendingMove(): void {
    if (pointerFrame !== 0) {
      window.cancelAnimationFrame(pointerFrame)
      pointerFrame = 0
    }
    const move = pendingMove
    pendingMove = null
    if (move) dispatchPointer(move)
  }

  $effect(() => {
    const target = pointerTarget
    if (!hasPointerSubscriber || !target) return

    let cachedRect: DOMRect | null = null
    let pointerInside = false
    let lastPointerId = 0
    let lastPointerType = 'mouse'

    const invalidateRect = () => {
      cachedRect = null
    }
    const getRect = () => {
      if (!cachedRect) cachedRect = target.getBoundingClientRect()
      return cachedRect
    }
    const toPayload = (type: PointerPayload['type'], event: PointerEvent): PointerPayload => {
      const rect = getRect()
      const x = event.clientX - rect.left
      const y = event.clientY - rect.top
      lastPointerId = event.pointerId
      lastPointerType = event.pointerType
      return {
        type,
        x,
        y,
        inside:
          type !== 'pointerleave' &&
          type !== 'pointercancel' &&
          x >= 0 &&
          x <= rect.width &&
          y >= 0 &&
          y <= rect.height,
        buttons: event.buttons,
        pointerId: event.pointerId,
        pointerType: event.pointerType
      }
    }

    const onPointerEnter = () => {
      invalidateRect()
      pointerInside = true
    }
    const onPointerMove = (event: PointerEvent) => {
      pointerInside = true
      pendingMove = toPayload('pointermove', event)
      if (pointerFrame !== 0) return
      pointerFrame = window.requestAnimationFrame(() => {
        pointerFrame = 0
        const move = pendingMove
        pendingMove = null
        if (move) dispatchPointer(move)
      })
    }
    const forwardDiscrete = (type: Exclude<PointerPayload['type'], 'pointermove'>, event: PointerEvent) => {
      flushPendingMove()
      if (type === 'pointerleave' || type === 'pointercancel') pointerInside = false
      else pointerInside = true
      dispatchPointer(toPayload(type, event))
    }
    const onPointerDown = (event: PointerEvent) => forwardDiscrete('pointerdown', event)
    const onPointerUp = (event: PointerEvent) => forwardDiscrete('pointerup', event)
    const onPointerCancel = (event: PointerEvent) => forwardDiscrete('pointercancel', event)
    const onPointerLeave = (event: PointerEvent) => {
      if (!pointerInside && !pendingMove) return
      forwardDiscrete('pointerleave', event)
    }
    const onBlur = () => {
      if (!pointerInside && !pendingMove) return
      if (pointerFrame !== 0) {
        window.cancelAnimationFrame(pointerFrame)
        pointerFrame = 0
      }
      pendingMove = null
      pointerInside = false
      dispatchPointer({
        type: 'pointerleave',
        x: -1,
        y: -1,
        inside: false,
        buttons: 0,
        pointerId: lastPointerId,
        pointerType: lastPointerType
      })
    }

    const resizeObserver = new ResizeObserver(invalidateRect)
    resizeObserver.observe(target)
    // Capture phase observes events inside `target` even if a child stops propagation, while
    // staying strictly scoped to the chat pane; `pointerenter`/`pointerleave` stay non-capturing
    // so they fire only on `target` itself, never on descendants.
    target.addEventListener('pointerenter', onPointerEnter, { passive: true })
    target.addEventListener('pointerleave', onPointerLeave, { passive: true })
    target.addEventListener('pointermove', onPointerMove, { passive: true, capture: true })
    target.addEventListener('pointerdown', onPointerDown, { passive: true, capture: true })
    target.addEventListener('pointerup', onPointerUp, { passive: true, capture: true })
    target.addEventListener('pointercancel', onPointerCancel, { passive: true, capture: true })
    window.addEventListener('resize', invalidateRect, { passive: true })
    window.addEventListener('blur', onBlur)

    return () => {
      resizeObserver.disconnect()
      target.removeEventListener('pointerenter', onPointerEnter)
      target.removeEventListener('pointerleave', onPointerLeave)
      target.removeEventListener('pointermove', onPointerMove, { capture: true })
      target.removeEventListener('pointerdown', onPointerDown, { capture: true })
      target.removeEventListener('pointerup', onPointerUp, { capture: true })
      target.removeEventListener('pointercancel', onPointerCancel, { capture: true })
      window.removeEventListener('resize', invalidateRect)
      window.removeEventListener('blur', onBlur)
      if (pointerFrame !== 0) window.cancelAnimationFrame(pointerFrame)
      pointerFrame = 0
      pendingMove = null
    }
  })

  function currentBridgeState() {
    return toBridgeState(getDerivedTheme(), {
      active,
      working,
      phase,
      turnCount,
      scrolled,
      mode,
      layout,
      reducedMotion
    })
  }

  function stageHtml(targetId: string, key: string, html: string): void {
    const existing = untrack(() => layers)
    const readyLayers = existing.filter((layer) => layer.ready)
    if (readyLayers.at(-1)?.key === key) {
      clearArmed()
      if (existing.length !== readyLayers.length) {
        layers = readyLayers
      }
      return
    }

    const initial = untrack(() => currentBridgeState())
    const token = ++nextToken
    clearArmed()
    armedLayer = { token, id: targetId }
    armBackgroundBootGuard(targetId)

    const nextLayer: BackgroundLayer = {
      token,
      id: targetId,
      key,
      srcdoc: wrapBackgroundHtml(html, initial),
      ready: false,
      pointerSubscribed: false
    }
    layers = [...readyLayers, nextLayer]
  }

  // Load and wrap the HTML only when the selected file ID or its on-disk version changes.
  // Theme/layout/chat state updates flow through postMessage so the iframe never reloads on live changes.
  $effect(() => {
    const targetId = id
    const version = getBackgroundVersion(targetId) ?? ''
    const key = `${targetId}:${version}`
    const cached = getCachedBackgroundHtml(targetId, version || null)
    if (cached !== null) {
      stageHtml(targetId, key, cached)
      return
    }

    let cancelled = false
    void readBackgroundHtml(targetId, version || null)
      .then((html) => {
        if (cancelled) return
        stageHtml(targetId, key, html)
      })
      .catch((cause) => {
        if (cancelled) return
        reportBackgroundError(targetId, getErrorMessage(cause))
      })

    return () => {
      cancelled = true
    }
  })

  // Listen for ready / runtime error messages from mounted background iframes.
  $effect(() => {
    const onMessage = (event: MessageEvent) => {
      const data = event.data as { type?: unknown; message?: unknown; enabled?: unknown } | null
      if (!data || typeof data !== 'object') return

      let matched: BackgroundLayer | null = null
      let matchedFrame: HTMLIFrameElement | null = null
      for (const layer of layers) {
        const frame = iframes.get(layer.token)
        if (frame && event.source === frame.contentWindow) {
          matched = layer
          matchedFrame = frame
          break
        }
      }
      if (!matched || !matchedFrame) return

      if (data.type === 'axome:pointer-subscribe') {
        matched.pointerSubscribed = data.enabled === true
        return
      }

      if (data.type === 'axome:ready') {
        clearArmed(matched.token)
        clearBackgroundError(matched.id)
        matchedFrame.contentWindow?.postMessage({ type: 'axome:state', ...untrack(() => currentBridgeState()) }, '*')
        if (!matched.ready) {
          matched.ready = true
          schedulePrune(matched.token)
        }
      } else if (data.type === 'axome:error') {
        clearArmed(matched.token)
        const message = typeof data.message === 'string' && data.message.trim() ? data.message : 'Script error'
        reportBackgroundError(matched.id, message)
      }
    }
    window.addEventListener('message', onMessage)
    return () => window.removeEventListener('message', onMessage)
  })

  // Push live theme, layout, and chat state changes into every mounted iframe.
  $effect(() => {
    const state = currentBridgeState()
    const currentLayers = layers
    for (const layer of currentLayers) {
      const win = iframes.get(layer.token)?.contentWindow
      if (win) win.postMessage({ type: 'axome:state', ...state }, '*')
    }
  })
</script>

{#each layers as layer (layer.token)}
  <iframe
    {@attach (node: HTMLIFrameElement) => {
      iframes.set(layer.token, node)
      return () => {
        iframes.delete(layer.token)
      }
    }}
    title="Chat background"
    sandbox="allow-scripts"
    srcdoc={layer.srcdoc}
    tabindex="-1"
    aria-hidden="true"
    style:color-scheme={polarity}
    class={cn(
      'pointer-events-none absolute inset-0 block h-full w-full border-0 transition-opacity ease-out',
      reducedMotion ? 'duration-0' : 'duration-200',
      layer.ready ? 'opacity-100' : 'opacity-0',
      className
    )}
  ></iframe>
{/each}
