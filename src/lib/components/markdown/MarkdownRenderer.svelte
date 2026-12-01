<script lang="ts">
  import './markdown.css'
  import { getAllContexts, mount, onDestroy, tick, unmount } from 'svelte'
  import { renderMarkdown } from './renderMarkdown'
  import { resolveMarkdownLocalPath, URL_SCHEME_RE } from '$lib/utils/mediaAssets'
  import { platform, type AssetHandle } from '$lib/platform'
  import { openLink } from '$lib/features/workbench/links/openLink'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { cn } from '$lib/utils/cn'

  let {
    source,
    folderPath,
    sessionId,
    filePath,
    linkOwner,
    documentPath,
    depth = 0,
    class: className
  }: {
    source: string
    folderPath?: string
    sessionId?: string | null
    filePath?: string | null
    linkOwner?: string
    documentPath?: string | null
    depth?: number
    class?: string
  } = $props()

  const componentContext = getAllContexts()
  let rendered = $state.raw<Awaited<ReturnType<typeof renderMarkdown>> | null>(null)
  let error = $state<string | null>(null)
  let root: HTMLDivElement
  let mountedCodeBlocks: Record<string, unknown>[] = []

  function unmountCodeBlocks() {
    for (const instance of mountedCodeBlocks) void unmount(instance)
    mountedCodeBlocks = []
  }

  function replaceUnavailableImage(node: HTMLImageElement): void {
    const fallback = document.createElement('span')
    fallback.className = 'text-muted'
    fallback.textContent = `Local image unavailable${node.alt ? `: ${node.alt}` : ''}`
    node.replaceWith(fallback)
  }

  // Document-scoped stream-backed images keyed by resolved project path; entries outlive source edits.
  interface ImageEntry {
    controller: AbortController
    url: Promise<string | null>
    handle: AssetHandle | null
  }
  const images = new Map<string, ImageEntry>()
  let generation = 0
  let context: string | undefined

  function disposeImage(entry: ImageEntry) {
    entry.controller.abort()
    entry.handle?.dispose()
    entry.handle = null
  }

  function invalidateImages() {
    generation++
    for (const entry of images.values()) disposeImage(entry)
    images.clear()
  }

  function loadImage(path: string, load: (signal: AbortSignal) => Promise<AssetHandle>): ImageEntry {
    const controller = new AbortController()
    const entry: ImageEntry = { controller, url: Promise.resolve(null), handle: null }
    entry.url = load(controller.signal).then(
      (handle) => {
        // Pruned or invalidated while pending: the late result is never published.
        if (controller.signal.aborted) {
          handle.dispose()
          return null
        }
        entry.handle = handle
        return handle.url
      },
      (cause) => {
        // Failures fall back for this render only; a later render retries.
        if (images.get(path) === entry) images.delete(path)
        throw cause
      }
    )
    images.set(path, entry)
    return entry
  }

  $effect(() => {
    const nextContext = JSON.stringify([folderPath ?? null, filePath ?? null])
    if (context !== undefined && context !== nextContext) {
      invalidateImages()
      rendered = null
      error = null
    }
    context = nextContext

    const current = ++generation
    const used = new Set<string>()
    const folder = folderPath
    const assets = platform.assets
    const loadLocalImage = folder
      ? (path: string) => {
          // A superseded render cannot start new loads.
          if (current !== generation) return Promise.resolve(null)
          used.add(path)
          return (images.get(path) ?? loadImage(path, (signal) => assets.load(folder, path, signal))).url
        }
      : undefined
    // Keep displayed URLs alive until the next document replaces their nodes.
    renderMarkdown(source, folderPath, filePath, loadLocalImage).then(
      async (result) => {
        if (current !== generation) return
        unmountCodeBlocks()
        rendered = result
        error = null
        await tick()
        if (current !== generation) return
        for (const [path, entry] of images) {
          if (used.has(path)) continue
          disposeImage(entry)
          images.delete(path)
        }
        if (result.codeBlocks.length > 0) {
          const { default: CodeBlock } = await import('./CodeBlock.svelte')
          if (current !== generation) return
          for (const [index, block] of result.codeBlocks.entries()) {
            const target = root.querySelector<HTMLElement>(`[data-axome-code="${index}"]`)
            if (!target) continue
            mountedCodeBlocks.push(
              mount(CodeBlock, {
                target,
                props: {
                  code: block.code,
                  lang: block.lang,
                  folderPath,
                  sessionId,
                  filePath,
                  depth
                },
                context: componentContext
              })
            )
          }
        }
        for (const [index, image] of result.images.entries()) {
          void image.then(({ url, local }) => {
            if (current !== generation) return
            const node = root.querySelector<HTMLImageElement>(`img[data-axome-image="${index}"]`)
            if (!node) return
            if (url === null) {
              replaceUnavailableImage(node)
            } else {
              if (local) {
                node.addEventListener(
                  'error',
                  () => {
                    if (current === generation && root.contains(node)) replaceUnavailableImage(node)
                  },
                  { once: true }
                )
              }
              node.src = url
              node.removeAttribute('aria-busy')
              node.removeAttribute('data-axome-image')
            }
          })
        }
      },
      (cause) => {
        if (current === generation) error = getErrorMessage(cause)
      }
    )
  })

  onDestroy(() => {
    invalidateImages()
    unmountCodeBlocks()
  })

  async function handleClick(event: MouseEvent) {
    const anchor = event.target instanceof Element ? event.target.closest('a') : null
    const href = anchor?.getAttribute('href')
    if (!anchor || !root.contains(anchor) || !href) return
    event.preventDefault()

    if (href.startsWith('#')) {
      let id = href.slice(1)
      try {
        id = decodeURIComponent(id)
      } catch {
        // Malformed percent escapes remain literal anchor text.
      }
      const target =
        root.querySelector<HTMLElement>(`[id="${CSS.escape(id)}"]`) ??
        root.querySelector<HTMLElement>(`[id="${CSS.escape('user-content-' + id)}"]`)
      target?.scrollIntoView({ block: 'start' })
      return
    }

    let target = href
    if (documentPath && !URL_SCHEME_RE.test(href) && !href.startsWith('//')) {
      // Like project documents, a query is not part of the linked file's name.
      target = href.replace(/\?[^#]*/, '')
    } else if (filePath && !URL_SCHEME_RE.test(href) && !href.startsWith('//')) {
      const hashIndex = href.indexOf('#')
      const pathPart = hashIndex !== -1 ? href.slice(0, hashIndex) : href
      const hashPart = hashIndex !== -1 ? href.slice(hashIndex) : ''
      const resolved = resolveMarkdownLocalPath(filePath, pathPart)
      if (resolved) target = `${resolved}${hashPart}`
    }
    const owner = linkOwner ?? folderPath
    void openLink(target, owner ? { folderPath: owner, sessionId, documentPath: documentPath ?? undefined } : undefined)
  }
</script>

{#if error}
  <p role="alert" class="px-6 py-4 text-danger">Markdown preview failed: {error}</p>
{/if}
<!-- Delegated clicks also receive native keyboard activation from rendered links and buttons. -->
<!-- svelte-ignore a11y_no_static_element_interactions, a11y_click_events_have_key_events -->
<div bind:this={root} class={cn('markdown-body px-6 py-4', className)} onclick={handleClick}>
  {#key rendered}
    {@html rendered?.html ?? ''}
  {/key}
</div>
