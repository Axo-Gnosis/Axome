<!--
  @component
  BrowserSurface — native WebKitGTK child-webview browser pane on desktop (via Tauri 2.13) with
  inline `.html` preview and open-in-browser fallback on web/remote hosts.
-->

<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import {
    Alert02Icon,
    ArrowUpRight01Icon,
    ChevronLeftIcon,
    ChevronRightIcon,
    CodeIcon,
    CopyIcon,
    Delete02Icon,
    Globe02Icon,
    Moon02Icon,
    RotateCcwIcon,
    Sun01Icon,
    Tick02Icon
  } from '@hugeicons/core-free-icons'
  import { backend } from '$lib/api/backend'
  import { platform, type BrowserViewBounds, type BrowserViewState } from '$lib/platform'
  import * as Alert from '$lib/components/ui/alert'
  import { Badge } from '$lib/components/ui/badge'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { Spinner } from '$lib/components/ui/progress'
  import * as Tabs from '$lib/components/ui/tabs'
  import { ToggleChip } from '$lib/components/ui/toggle-chip'
  import PanelHeader from '$lib/components/layout/PanelHeader.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { getAppliedZoomLevel } from '$lib/features/app-shell/zoom/state.svelte'
  import { buildBrowserThemeSlot } from '$lib/features/theme/browserThemeSync.svelte'
  import { getActivePolarity } from '$lib/features/theme/state.svelte'
  import type { BrowserTab } from '$lib/features/workbench/model'
  import { updateBrowserTab } from '$lib/features/workbench/rightPane.svelte'
  import type { BrowserColorScheme, BrowserTelemetry } from '$lib/types/backend'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { cn } from '$lib/utils/cn'
  import { hostOf, locationKey } from '$lib/utils/location'
  import { createBrowserOcclusionObserver } from './occlusion.svelte'
  import { fileUrlToDiskLocation, formatBrowserDisplayUrl, isFileUrl, resolveAddressBarInput } from './service.svelte'
  import { buildWebLocalHtmlDoc } from './webLocalPreview'

  const MAX_TELEMETRY_ENTRIES = 200

  let { tab }: { tab: BrowserTab } = $props()

  let viewportEl = $state<HTMLDivElement | null>(null)
  let inlineFrameEl = $state<HTMLIFrameElement | null>(null)

  let draftUrl = $state('')
  let urlFocused = $state(false)
  let loading = $state(false)
  let canGoBack = $state(false)
  let canGoForward = $state(false)
  let devtoolsOpen = $state(false)
  let colorScheme = $state<BrowserColorScheme>('auto')
  let consoleErrors = $state(0)
  let failedRequests = $state(0)
  let loadError = $state<string | null>(null)
  let occluded = $state(false)

  let telemetry = $state<BrowserTelemetry>({ seq: 0, console: [], network: [] })
  let badgeSeq = 0
  let logSeq = 0
  let lastClearedSeq = 0
  let drawerOpen = $state(false)
  let drawerTab = $state<'console' | 'network'>('console')
  let failedOnly = $state(false)
  let copiedLogs = $state(false)

  // Inline local/remote .html preview state (web client or remote-host .html on desktop).
  let inlineHtml = $state<string | null>(null)
  let inlineError = $state<string | null>(null)
  let inlineNonce = $state(0)
  let lastBounds: BrowserViewBounds = { x: 0, y: 0, width: 1, height: 1 }

  const currentUrl = $derived(tab.url || 'about:blank')
  const displayUrl = $derived(formatBrowserDisplayUrl(currentUrl, tab.displayUrl))
  const appPolarity = $derived(getActivePolarity())
  const effectivePolarity = $derived(colorScheme === 'auto' ? appPolarity : colorScheme)
  const documentHost = $derived(tab.fileHost !== undefined ? tab.fileHost : hostOf(tab.folderPath))
  const isFile = $derived(isFileUrl(currentUrl))
  const isRemoteFile = $derived(isFile && documentHost !== null)
  const useNativeView = $derived(Boolean(platform.native?.browser) && !isRemoteFile)
  const totalIssues = $derived(consoleErrors + failedRequests)
  const canOpenExternal = $derived(/^https?:\/\//i.test(currentUrl))
  const filteredNetwork = $derived(
    failedOnly
      ? telemetry.network.filter((e) => e.failure !== null || (e.status !== null && e.status >= 400))
      : telemetry.network
  )

  const currentThemeSlot = $derived.by(() => buildBrowserThemeSlot(effectivePolarity))

  // Rebuild inline srcdoc only when HTML content or Reload nonce changes; theme updates stream via postMessage.
  const inlineSrcdoc = $derived.by(() => {
    void inlineNonce
    if (inlineHtml === null) return ''
    const slot = untrack(() => currentThemeSlot)
    return buildWebLocalHtmlDoc(inlineHtml, slot)
  })

  $effect(() => {
    const frame = inlineFrameEl
    if (!frame?.contentWindow || inlineHtml === null) return
    frame.contentWindow.postMessage({ type: 'axome:theme', theme: currentThemeSlot }, '*')
  })

  function measureLogicalBounds(): BrowserViewBounds {
    const rect = viewportEl?.getBoundingClientRect()
    const zoom = platform.native ? getAppliedZoomLevel() : 1
    if (!rect || rect.width < 2 || rect.height < 2) {
      return { x: 0, y: 0, width: 1, height: 1 }
    }
    return {
      x: Math.max(0, Math.round(rect.left * zoom)),
      y: Math.max(0, Math.round(rect.top * zoom)),
      width: Math.max(1, Math.round(rect.width * zoom)),
      height: Math.max(1, Math.round(rect.height * zoom))
    }
  }

  let lastNativeUrl = ''

  function applyNativeState(state: BrowserViewState): void {
    const nextUrl = state.url || 'about:blank'
    lastNativeUrl = nextUrl
    loading = state.loading
    canGoBack = state.canGoBack
    canGoForward = state.canGoForward
    devtoolsOpen = state.devtoolsOpen
    colorScheme = state.colorScheme
    consoleErrors = state.consoleErrors
    failedRequests = state.failedRequests
    loadError = state.error ?? null
    const patch: { url: string; title: string; displayUrl?: string | null } = {
      url: nextUrl,
      title: state.title
    }
    if (nextUrl !== tab.url) {
      patch.displayUrl = null
    }
    updateBrowserTab(tab.folderPath, tab.id, patch)
  }

  function navigateTo(raw: string): void {
    const resolved = resolveAddressBarInput(raw, currentUrl, tab.displayUrl, tab.folderPath)
    const sameUrl = resolved.url === currentUrl
    loadError = null
    updateBrowserTab(tab.folderPath, tab.id, {
      url: resolved.url,
      displayUrl: resolved.displayUrl ?? null,
      fileHost: isFileUrl(resolved.url) ? tab.fileHost : undefined
    })
    const targetIsRemoteFile = isFileUrl(resolved.url) && documentHost !== null
    const willUseNative = Boolean(platform.native?.browser) && !targetIsRemoteFile
    if (willUseNative && platform.native?.browser) {
      if (nativeReady) {
        lastNativeUrl = resolved.url
        void platform.native.browser.navigate(tab.id, resolved.url).catch((err) => {
          loadError = getErrorMessage(err)
        })
      } else {
        ensureNativeView?.(resolved.url)
      }
    } else if (isFileUrl(resolved.url) && sameUrl) {
      void loadInlineFile(resolved.url)
    }
  }

  function submitUrl(e: SubmitEvent): void {
    e.preventDefault()
    const trimmed = draftUrl.trim()
    if (!trimmed) return
    navigateTo(trimmed)
    ;(document.activeElement as HTMLElement | null)?.blur()
  }

  function toggleColorScheme(): void {
    const next: BrowserColorScheme = effectivePolarity === 'dark' ? 'light' : 'dark'
    colorScheme = next === appPolarity ? 'auto' : next
    if (useNativeView && nativeReady && platform.native?.browser) {
      void platform.native.browser.setColorScheme(tab.id, colorScheme).catch(() => {})
    }
  }

  function reloadPage(): void {
    loadError = null
    if (useNativeView && platform.native?.browser) {
      if (nativeReady) {
        void platform.native.browser.reload(tab.id).catch((err) => {
          loadError = getErrorMessage(err)
        })
      } else {
        ensureNativeView?.(currentUrl)
      }
    } else if (isFile) {
      void loadInlineFile()
    }
  }

  async function toggleDevtools(): Promise<void> {
    if (!useNativeView || !nativeReady || !platform.native?.browser) return
    try {
      devtoolsOpen = await platform.native.browser.toggleDevtools(tab.id)
    } catch {
      // Ignore if webview isn't ready yet.
    }
  }

  async function clearTelemetry(): Promise<void> {
    const clearedSnap =
      useNativeView && platform.native?.browser
        ? await platform.native.browser.telemetry(tab.id, true).catch(() => null)
        : null
    const clearedAt = clearedSnap?.seq ?? lastClearedSeq
    lastClearedSeq = Math.max(lastClearedSeq, clearedAt)
    logSeq = Math.max(logSeq, clearedAt)
    telemetry = {
      seq: logSeq,
      console: telemetry.console.filter((e) => e.seq > lastClearedSeq),
      network: telemetry.network.filter((e) => e.seq > lastClearedSeq)
    }
    if (clearedAt >= badgeSeq) {
      badgeSeq = clearedAt
      consoleErrors = 0
      failedRequests = 0
    }
  }

  async function copyTelemetry(): Promise<void> {
    const lines =
      drawerTab === 'console'
        ? telemetry.console.map((e) => `[${e.level}] ${e.text}`)
        : filteredNetwork.map((e) => `${e.method} ${e.status ?? 'ERR'} ${e.url}${e.failure ? ` (${e.failure})` : ''}`)
    if (!lines.length) return
    await copyToClipboard(lines.join('\n'))
    copiedLogs = true
    setTimeout(() => (copiedLogs = false), 1500)
  }

  let inlineLoadGen = 0
  async function loadInlineFile(urlOverride?: string): Promise<void> {
    const targetUrl = urlOverride ?? currentUrl
    const loc = fileUrlToDiskLocation(targetUrl)
    if (!loc) {
      inlineHtml = null
      inlineError = `Cannot read local file URL: ${targetUrl}`
      return
    }
    const gen = ++inlineLoadGen
    inlineError = null
    loading = true
    try {
      const content = await backend.files.read(locationKey(documentHost, loc.dir), loc.file)
      if (gen !== inlineLoadGen) return
      inlineHtml = content.content
      inlineNonce++
    } catch (err) {
      if (gen !== inlineLoadGen) return
      inlineHtml = null
      inlineError = getErrorMessage(err)
    } finally {
      if (gen === inlineLoadGen) loading = false
    }
  }

  $effect(() => {
    const url = currentUrl
    if (!useNativeView && isFileUrl(url)) {
      void loadInlineFile(url)
    } else {
      inlineHtml = null
      inlineError = null
    }
  })

  // Reload when an already-mounted tab is re-activated via `reuseUrl` (e.g. Preview in Browser or `present: true`).
  let lastSeenReloadNonce = untrack(() => tab.reloadNonce ?? 0)
  $effect(() => {
    const nonce = tab.reloadNonce ?? 0
    if (nonce === lastSeenReloadNonce) return
    lastSeenReloadNonce = nonce
    if (isFile) reloadPage()
  })

  // Auto-reload any file:// page (both desktop native WebKitGTK and web/remote inline preview) on disk edits.
  $effect(() => {
    const url = currentUrl
    if (!isFileUrl(url)) return
    const loc = fileUrlToDiskLocation(url)
    if (!loc) return

    const controller = new AbortController()
    let reloadTimer: ReturnType<typeof setTimeout> | undefined
    const host = documentHost

    void backend.files
      .watch(locationKey(host, loc.dir), loc.file, controller.signal, () => {
        clearTimeout(reloadTimer)
        reloadTimer = setTimeout(() => {
          reloadTimer = undefined
          if (controller.signal.aborted) return
          if (useNativeView && nativeReady && platform.native?.browser) {
            void platform.native.browser.reload(tab.id).catch(() => {})
          } else if (!useNativeView) {
            void loadInlineFile(url)
          }
        }, 80)
      })
      .catch(() => {})

    return () => {
      clearTimeout(reloadTimer)
      controller.abort()
    }
  })

  // Lazily fetch the full telemetry snapshot when the user opens the drawer, merging any live
  // deltas that arrived after `snap.seq` without duplicating buffered entries.
  $effect(() => {
    if (!drawerOpen || !useNativeView || !nativeReady || !platform.native?.browser) return
    let cancelled = false
    void platform.native.browser
      .telemetry(tab.id, false)
      .then((snap) => {
        if (cancelled || snap.seq < lastClearedSeq) return
        const newerConsole = telemetry.console.filter((e) => e.seq > snap.seq && e.seq > lastClearedSeq)
        const newerNetwork = telemetry.network.filter((e) => e.seq > snap.seq && e.seq > lastClearedSeq)
        const nextSeq = Math.max(snap.seq, logSeq)
        telemetry = {
          seq: nextSeq,
          console: [...snap.console, ...newerConsole].slice(-MAX_TELEMETRY_ENTRIES),
          network: [...snap.network, ...newerNetwork].slice(-MAX_TELEMETRY_ENTRIES)
        }
        logSeq = nextSeq
      })
      .catch(() => {})
    return () => {
      cancelled = true
      telemetry = { seq: 0, console: [], network: [] }
      logSeq = 0
    }
  })

  // Keep native child-webview bounds and visibility in sync with applied zoom, occlusion, drawer, and load errors.
  let nativeReady = $state(false)
  let ensureNativeView: ((urlOverride?: string) => void) | null = null
  let boundsRafId = 0

  function syncNativeBounds(): void {
    const browserApi = platform.native?.browser
    if (!browserApi || !nativeReady) return
    const bounds = measureLogicalBounds()
    lastBounds = bounds
    const shouldShow = useNativeView && !occluded && loadError === null && bounds.width >= 2 && bounds.height >= 2
    void browserApi.setBounds(tab.id, bounds, shouldShow).catch(() => {})
  }

  function scheduleNativeBounds(): void {
    if (boundsRafId !== 0) return
    boundsRafId = requestAnimationFrame(() => {
      boundsRafId = 0
      syncNativeBounds()
    })
  }

  $effect(() => {
    void loadError
    if (useNativeView && !nativeReady) {
      if (loadError === null) ensureNativeView?.()
      return
    }
    if (!nativeReady) return
    void getAppliedZoomLevel()
    void occluded
    void useNativeView
    void drawerOpen
    syncNativeBounds()
  })

  // Follow external URL updates on the same tab (e.g. `present: true` reusing this tab with a new URL).
  $effect(() => {
    const next = currentUrl
    if (!nativeReady || !useNativeView || !platform.native?.browser) return
    if (next === lastNativeUrl) return
    lastNativeUrl = next
    void platform.native.browser.navigate(tab.id, next).catch((err) => {
      loadError = getErrorMessage(err)
    })
  })

  onMount(() => {
    const browserApi = platform.native?.browser
    if (!browserApi) return

    let disposed = false
    let ensured = false
    let ensuring = false
    let unsubState: (() => void) | undefined
    let unsubTelemetry: (() => void) | undefined

    const stopOcclusion = createBrowserOcclusionObserver(
      () => viewportEl,
      (next) => {
        occluded = next
      }
    )

    const resizeObserver = new ResizeObserver(() => {
      scheduleNativeBounds()
    })
    if (viewportEl) resizeObserver.observe(viewportEl)
    window.addEventListener('resize', scheduleNativeBounds)

    void browserApi
      .onState((state) => {
        if (disposed || state.id !== tab.id) return
        applyNativeState(state)
      })
      .then((unsub) => {
        if (disposed) unsub()
        else unsubState = unsub
      })
      .catch(() => {})

    void browserApi
      .onTelemetry((event) => {
        if (disposed || event.id !== tab.id) return
        if (event.seq >= badgeSeq) {
          badgeSeq = event.seq
          consoleErrors = event.consoleErrors
          failedRequests = event.failedRequests
        }
        if (event.clearedSeq && event.clearedSeq > lastClearedSeq) {
          lastClearedSeq = event.clearedSeq
          if (drawerOpen) {
            telemetry = {
              seq: Math.max(logSeq, event.clearedSeq),
              console: telemetry.console.filter((e) => e.seq > lastClearedSeq),
              network: telemetry.network.filter((e) => e.seq > lastClearedSeq)
            }
            logSeq = Math.max(logSeq, event.clearedSeq)
          }
        }
        if (!drawerOpen) return
        const minSeq = Math.max(logSeq, lastClearedSeq)
        const newConsole = (event.consoleEntries ?? []).filter((e) => e.seq > minSeq)
        const newNetwork = (event.networkEntries ?? []).filter((e) => e.seq > minSeq)
        if (newConsole.length || newNetwork.length) {
          let nextConsole = telemetry.console
          if (newConsole.length) {
            nextConsole = [...nextConsole, ...newConsole]
            if (nextConsole.length > MAX_TELEMETRY_ENTRIES) {
              nextConsole.splice(0, nextConsole.length - MAX_TELEMETRY_ENTRIES)
            }
          }
          let nextNetwork = telemetry.network
          if (newNetwork.length) {
            nextNetwork = [...nextNetwork, ...newNetwork]
            if (nextNetwork.length > MAX_TELEMETRY_ENTRIES) {
              nextNetwork.splice(0, nextNetwork.length - MAX_TELEMETRY_ENTRIES)
            }
          }
          const nextSeq = Math.max(logSeq, event.seq)
          telemetry = { seq: nextSeq, console: nextConsole, network: nextNetwork }
          logSeq = nextSeq
        } else if (event.seq > logSeq) {
          logSeq = event.seq
        }
      })
      .then((unsub) => {
        if (disposed) unsub()
        else unsubTelemetry = unsub
      })
      .catch(() => {})

    ensureNativeView = (urlOverride?: string) => {
      const targetUrl = urlOverride ?? currentUrl
      const targetIsRemoteFile = isFileUrl(targetUrl) && documentHost !== null
      if (disposed || ensured || ensuring || targetIsRemoteFile) return
      ensuring = true
      const initialBounds = measureLogicalBounds()
      lastBounds = initialBounds
      const initialVisible = !occluded && loadError === null && initialBounds.width >= 2 && initialBounds.height >= 2
      lastNativeUrl = targetUrl
      void browserApi
        .ensure({
          id: tab.id,
          url: targetUrl,
          bounds: initialBounds,
          visible: initialVisible,
          colorScheme,
          reloadIfExisting: isFileUrl(targetUrl)
        })
        .then((state) => {
          ensuring = false
          if (disposed) {
            void browserApi.setBounds(tab.id, lastBounds, false).catch(() => {})
            return
          }
          ensured = true
          nativeReady = true
          applyNativeState(state)
          syncNativeBounds()
        })
        .catch((err) => {
          ensuring = false
          if (disposed) return
          loadError = getErrorMessage(err)
        })
    }

    if (useNativeView) ensureNativeView()

    return () => {
      disposed = true
      ensureNativeView = null
      nativeReady = false
      if (boundsRafId !== 0) {
        cancelAnimationFrame(boundsRafId)
        boundsRafId = 0
      }
      stopOcclusion()
      resizeObserver.disconnect()
      window.removeEventListener('resize', scheduleNativeBounds)
      unsubState?.()
      unsubTelemetry?.()
      // Switching away hides the child webview (preserving DOM/scroll/HMR);
      // removing the tab in `rightPane.svelte.ts` destroys it.
      if (ensured || ensuring) {
        void browserApi.setBounds(tab.id, lastBounds, false).catch(() => {})
      }
    }
  })
</script>

<div class="flex min-h-0 flex-1 flex-col bg-ground">
  <PanelHeader class="gap-1.5 px-2">
    {#snippet left()}
      <div class="flex min-w-0 flex-1 items-center gap-1">
        <IconButton
          size="sm"
          tooltip="Back"
          disabled={!useNativeView || !canGoBack}
          onclick={() => {
            if (useNativeView) void platform.native?.browser.back(tab.id).catch(() => {})
          }}
        >
          <Icon icon={ChevronLeftIcon} size={14} />
        </IconButton>
        <IconButton
          size="sm"
          tooltip="Forward"
          disabled={!useNativeView || !canGoForward}
          onclick={() => {
            if (useNativeView) void platform.native?.browser.forward(tab.id).catch(() => {})
          }}
        >
          <Icon icon={ChevronRightIcon} size={14} />
        </IconButton>
        <IconButton size="sm" tooltip="Reload" onclick={reloadPage}>
          {#if loading}
            <Spinner size={14} />
          {:else}
            <Icon icon={RotateCcwIcon} size={14} />
          {/if}
        </IconButton>
        <form class="min-w-0 flex-1" onsubmit={submitUrl}>
          <Input
            value={urlFocused ? draftUrl : displayUrl}
            oninput={(e) => {
              draftUrl = (e.currentTarget as HTMLInputElement).value
            }}
            placeholder="http://localhost:5173 or path to .html"
            aria-label="Browser address"
            class="h-6 px-2 font-mono text-xs"
            onfocus={(e) => {
              draftUrl = displayUrl
              urlFocused = true
              ;(e.currentTarget as HTMLInputElement).select()
            }}
            onblur={() => {
              urlFocused = false
            }}
          />
        </form>
      </div>
    {/snippet}
    {#snippet right()}
      <div class="flex shrink-0 items-center gap-1">
        <IconButton
          size="sm"
          active={colorScheme !== 'auto'}
          tooltip={effectivePolarity === 'dark' ? 'Switch page to light theme' : 'Switch page to dark theme'}
          onclick={toggleColorScheme}
        >
          <Icon icon={effectivePolarity === 'dark' ? Moon02Icon : Sun01Icon} size={14} />
        </IconButton>
        {#if useNativeView}
          <IconButton
            size="sm"
            active={devtoolsOpen}
            tooltip="Toggle Web Inspector"
            onclick={() => void toggleDevtools()}
          >
            <Icon icon={CodeIcon} size={14} />
          </IconButton>
        {/if}
        {#if useNativeView && (totalIssues > 0 || drawerOpen)}
          <Button
            size="xs"
            variant={drawerOpen ? 'accent' : 'ghost'}
            aria-pressed={drawerOpen}
            class="h-6 gap-1 px-1.5"
            onclick={() => (drawerOpen = !drawerOpen)}
          >
            <Icon icon={Alert02Icon} size={13} class={totalIssues > 0 ? 'text-danger' : 'text-muted'} />
            <Badge variant={totalIssues > 0 ? 'danger' : 'default'} class="px-1 py-0 text-2xs">
              {totalIssues}
            </Badge>
          </Button>
        {/if}
        <IconButton
          size="sm"
          tooltip="Open in external browser"
          disabled={!canOpenExternal}
          onclick={() => {
            if (canOpenExternal) void platform.links.openExternal(currentUrl)
          }}
        >
          <Icon icon={ArrowUpRight01Icon} size={14} />
        </IconButton>
      </div>
    {/snippet}
  </PanelHeader>

  <div bind:this={viewportEl} class="relative flex min-h-0 flex-1 overflow-hidden bg-ground">
    {#if useNativeView}
      {#if loadError}
        <div class="flex flex-1 items-center justify-center p-6">
          <div class="w-full max-w-md">
            <Alert.Root variant="danger">
              <Alert.Title>Page could not be loaded</Alert.Title>
              <Alert.Description class="space-y-3">
                <p class="break-words">{loadError}</p>
                <div class="flex items-center gap-2">
                  <Button size="xs" variant="outline" onclick={reloadPage}>Retry</Button>
                  {#if canOpenExternal}
                    <Button size="xs" variant="ghost" onclick={() => void platform.links.openExternal(currentUrl)}>
                      Open Externally
                    </Button>
                  {/if}
                </div>
              </Alert.Description>
            </Alert.Root>
          </div>
        </div>
      {:else if !nativeReady}
        <div class="pointer-events-none flex flex-1 items-center justify-center text-sm text-muted">
          Opening browser…
        </div>
      {/if}
    {:else if isFile}
      {#if inlineError}
        <div class="flex flex-1 items-center justify-center p-6">
          <div class="w-full max-w-md">
            <Alert.Root variant="danger">
              <Alert.Title>Could not load HTML file</Alert.Title>
              <Alert.Description class="space-y-3">
                <p class="break-words">{inlineError}</p>
                <Button size="xs" variant="outline" onclick={() => void loadInlineFile()}>Retry</Button>
              </Alert.Description>
            </Alert.Root>
          </div>
        </div>
      {:else if inlineHtml !== null}
        <iframe
          bind:this={inlineFrameEl}
          title={displayUrl || 'HTML Preview'}
          sandbox="allow-scripts allow-forms allow-modals allow-popups"
          srcdoc={inlineSrcdoc}
          class="h-full w-full border-0 bg-ground"
        ></iframe>
      {:else}
        <div class="flex flex-1 items-center justify-center text-sm text-muted">Loading preview…</div>
      {/if}
    {:else}
      <div class="flex flex-1 items-center justify-center p-6">
        <div class="flex w-full max-w-md flex-col gap-3 rounded-xl border border-edge bg-surface p-5">
          <div class="flex items-center gap-2 text-bright">
            <Icon icon={Globe02Icon} size={16} class="text-accent" />
            <span class="text-sm font-medium">Embedded browser requires Desktop</span>
          </div>
          <p class="text-xs text-muted">
            Live embedded browsing runs natively in the Axome desktop app. Open this page in a browser tab instead.
          </p>
          {#if currentUrl && currentUrl !== 'about:blank'}
            <div class="truncate rounded-md border border-edge bg-ground px-2.5 py-1.5 font-mono text-xs text-fg">
              {currentUrl}
            </div>
            <div class="flex items-center gap-2 pt-1">
              <Button
                size="sm"
                onclick={() => {
                  if (canOpenExternal) void platform.links.openExternal(currentUrl)
                }}
                disabled={!canOpenExternal}
              >
                Open in Browser Tab
                <Icon icon={ArrowUpRight01Icon} size={13} />
              </Button>
            </div>
          {/if}
        </div>
      </div>
    {/if}
  </div>

  {#if useNativeView && drawerOpen}
    <div class="flex h-48 shrink-0 flex-col border-t border-edge bg-surface">
      <div class="flex h-8 shrink-0 items-center justify-between gap-2 border-b border-edge px-2">
        <Tabs.Root value={drawerTab} onValueChange={(v) => (drawerTab = v as 'console' | 'network')}>
          <Tabs.List>
            <Tabs.Trigger value="console" class="px-2 py-0.5 text-xs">
              Console ({telemetry.console.length})
            </Tabs.Trigger>
            <Tabs.Trigger value="network" class="px-2 py-0.5 text-xs">
              Network ({telemetry.network.length})
            </Tabs.Trigger>
          </Tabs.List>
        </Tabs.Root>
        <div class="flex items-center gap-1">
          {#if drawerTab === 'network'}
            <ToggleChip pressed={failedOnly} onclick={() => (failedOnly = !failedOnly)}>Failed Only</ToggleChip>
          {/if}
          <IconButton size="sm" tooltip="Copy logs" onclick={() => void copyTelemetry()}>
            <Icon icon={copiedLogs ? Tick02Icon : CopyIcon} size={13} class={copiedLogs ? 'text-success' : undefined} />
          </IconButton>
          <IconButton size="sm" tooltip="Clear logs" onclick={() => void clearTelemetry()}>
            <Icon icon={Delete02Icon} size={13} />
          </IconButton>
        </div>
      </div>
      <div class="min-h-0 flex-1 overflow-y-auto p-2 font-mono text-xs">
        {#if drawerTab === 'console'}
          {#if telemetry.console.length === 0}
            <p class="py-4 text-center text-muted">No console messages yet.</p>
          {:else}
            <div class="flex flex-col gap-1">
              {#each telemetry.console as entry (entry.seq)}
                <div
                  class={cn(
                    'flex items-start gap-2 rounded px-1.5 py-0.5 break-all whitespace-pre-wrap',
                    entry.level === 'error'
                      ? 'bg-danger-bg text-danger-bright'
                      : entry.level === 'warn' || entry.level === 'warning'
                        ? 'bg-warning-bg text-warning-bright'
                        : 'text-fg'
                  )}
                >
                  <span class="shrink-0 uppercase opacity-70">{entry.level}</span>
                  <span class="min-w-0 flex-1">{entry.text}</span>
                </div>
              {/each}
            </div>
          {/if}
        {:else if filteredNetwork.length === 0}
          <p class="py-4 text-center text-muted">No network requests recorded.</p>
        {:else}
          <div class="flex flex-col gap-1">
            {#each filteredNetwork as entry (entry.seq)}
              {@const isErr = entry.failure !== null || (entry.status !== null && entry.status >= 400)}
              <div
                class={cn(
                  'flex items-baseline gap-2 rounded px-1.5 py-0.5 break-all',
                  isErr ? 'bg-danger-bg text-danger-bright' : 'text-fg'
                )}
              >
                <span class="shrink-0 font-semibold">{entry.method}</span>
                <span class="shrink-0 opacity-80">{entry.status ?? 'ERR'}</span>
                <span class="min-w-0 flex-1 truncate">{entry.url}</span>
                {#if entry.failure}
                  <span class="shrink-0 text-danger">{entry.failure}</span>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  {/if}
</div>
