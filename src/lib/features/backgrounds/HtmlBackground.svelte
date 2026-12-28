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
    class?: string
  } = $props()

  let layers = $state<BackgroundLayer[]>([])
  const iframes = new Map<number, HTMLIFrameElement>()
  let nextToken = 0
  let pruneTimer: ReturnType<typeof setTimeout> | null = null
  let armedLayer: { token: number; id: string } | null = null
  let reducedMotion = $state(
    typeof window !== 'undefined' ? window.matchMedia('(prefers-reduced-motion: reduce)').matches : false
  )

  const polarity = $derived(getDerivedTheme().polarity)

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
      ready: false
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
      const data = event.data as { type?: unknown; message?: unknown } | null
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
