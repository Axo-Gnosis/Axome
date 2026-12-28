<!--
  @component
  HtmlBackground — renders a user-authored `.html` background inside a sandboxed
  `srcdoc` iframe with strict CSP and pushes live theme, layout, and chat state over `postMessage`.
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
    readBackgroundHtml,
    reportBackgroundError
  } from './state.svelte'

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

  let iframe = $state<HTMLIFrameElement | null>(null)
  let srcdoc = $state<string | null>(null)
  let loadedKey = $state('')
  let reducedMotion = $state(
    typeof window !== 'undefined' ? window.matchMedia('(prefers-reduced-motion: reduce)').matches : false
  )

  onMount(() => {
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)')
    reducedMotion = mq.matches
    const onMotion = (event: MediaQueryListEvent) => {
      reducedMotion = event.matches
    }
    mq.addEventListener('change', onMotion)
    return () => mq.removeEventListener('change', onMotion)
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

  function pushState(): void {
    const win = iframe?.contentWindow
    if (!win) return
    win.postMessage({ type: 'axome:state', ...currentBridgeState() }, '*')
  }

  let armedKey = ''

  // Load and wrap the HTML only when the selected file ID or its on-disk version changes.
  // Theme/layout/chat state updates flow through postMessage so the iframe never reloads on live changes.
  $effect(() => {
    const targetId = id
    const version = getBackgroundVersion(targetId) ?? ''
    let cancelled = false
    const key = `${targetId}:${version}`

    void readBackgroundHtml(targetId, version || null)
      .then((html) => {
        if (cancelled) return
        const initial = untrack(() => currentBridgeState())
        armedKey = key
        armBackgroundBootGuard(targetId)
        loadedKey = key
        srcdoc = wrapBackgroundHtml(html, initial)
      })
      .catch((cause) => {
        if (cancelled) return
        if (armedKey === key) {
          armedKey = ''
          clearBackgroundBootGuard(targetId)
        }
        reportBackgroundError(targetId, getErrorMessage(cause))
      })

    return () => {
      cancelled = true
      if (armedKey === key) {
        armedKey = ''
        clearBackgroundBootGuard(targetId)
      }
    }
  })

  // Listen for ready / runtime error messages from this specific iframe only.
  $effect(() => {
    const targetId = id
    const onMessage = (event: MessageEvent) => {
      if (!iframe || event.source !== iframe.contentWindow) return
      const data = event.data as { type?: unknown; message?: unknown } | null
      if (!data || typeof data !== 'object') return
      if (data.type === 'axome:ready') {
        armedKey = ''
        clearBackgroundBootGuard(targetId)
        clearBackgroundError(targetId)
        pushState()
      } else if (data.type === 'axome:error') {
        armedKey = ''
        clearBackgroundBootGuard(targetId)
        const message = typeof data.message === 'string' && data.message.trim() ? data.message : 'Script error'
        reportBackgroundError(targetId, message)
      }
    }
    window.addEventListener('message', onMessage)
    return () => window.removeEventListener('message', onMessage)
  })

  // Push live theme, layout, and chat state changes into the running iframe.
  $effect(() => {
    const state = currentBridgeState()
    const win = iframe?.contentWindow
    if (!win || !srcdoc) return
    win.postMessage({ type: 'axome:state', ...state }, '*')
  })
</script>

{#if srcdoc !== null}
  {#key loadedKey}
    <iframe
      bind:this={iframe}
      title="Chat background"
      sandbox="allow-scripts"
      {srcdoc}
      tabindex="-1"
      aria-hidden="true"
      class={cn('pointer-events-none absolute inset-0 block h-full w-full border-0', className)}
    ></iframe>
  {/key}
{/if}
