<script lang="ts">
  import './markdown.css'
  import { getAllContexts, mount, onDestroy, tick, unmount } from 'svelte'
  import { renderMarkdown } from './renderMarkdown'
  import { createMarkdownImageLoader, type MarkdownImageLoader } from '$lib/utils/imageLoader'
  import { openMarkdownTarget } from '$lib/features/workbench/links/openLink'
  import { loadSessionAsset } from '$lib/features/workbench/links/sessionAsset'
  import { platform } from '$lib/platform'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { cn } from '$lib/utils/cn'
  import { decodeUrlPath, isSessionUrl } from '$lib/utils/urls'

  let {
    source,
    folderPath,
    sessionId,
    depth = 0,
    class: className
  }: {
    source: string
    folderPath?: string
    sessionId?: string | null
    depth?: number
    class?: string
  } = $props()

  const componentContext = getAllContexts()
  // Read through deriveds: a parent that re-renders with equal values must not render the document again.
  const text = $derived(source)
  const folder = $derived(folderPath)
  const session = $derived(sessionId)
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

  // Document-scoped stream-backed images; replaced when the document's location or session changes.
  let images: MarkdownImageLoader | null = null
  let generation = 0
  let context: string | undefined

  function invalidateImages() {
    generation++
    images?.dispose()
    images = null
  }

  $effect(() => {
    const nextContext = JSON.stringify([folder ?? null, session ?? null])
    if (context !== undefined && context !== nextContext) {
      invalidateImages()
      rendered = null
      error = null
    }
    context = nextContext

    const current = ++generation
    const used = new Set<string>()
    const loader = folder
      ? (images ??= createMarkdownImageLoader((path, signal) =>
          isSessionUrl(path)
            ? loadSessionAsset(folder, session, path, signal)
            : platform.assets.load(folder, path, signal)
        ))
      : null
    const loadImage = loader
      ? (path: string) => {
          // A superseded render cannot start new loads.
          if (current !== generation) return Promise.resolve(null)
          used.add(path)
          return loader.load(path)
        }
      : undefined
    // Keep displayed URLs alive until the next document replaces their nodes.
    renderMarkdown(text, folder, loadImage).then(
      async (result) => {
        if (current !== generation) return
        unmountCodeBlocks()
        rendered = result
        error = null
        await tick()
        if (current !== generation) return
        loader?.prune(used)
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
      const id = decodeUrlPath(href.slice(1))
      const selector = `[id="${CSS.escape(id)}"], [id="${CSS.escape('user-content-' + id)}"]`
      // A reply renders as several blocks, each with its own footnote ids: look in this block first.
      const target =
        root.querySelector(selector) ?? root.closest('[data-slot="message-response"]')?.querySelector(selector)
      target?.scrollIntoView({ block: 'start' })
      return
    }

    openMarkdownTarget(href, { folderPath, sessionId })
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
