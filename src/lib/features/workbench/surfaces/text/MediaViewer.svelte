<script lang="ts">
  // Desktop asset:// URL → WebView fetches direct from disk: zero IPC overhead
  // and full HTTP-Range support, so <video> seek works. Requires
  // app.security.assetProtocol enabled in src-tauri/tauri.conf.json.
  // Web streams the whole file into a Blob URL; playback/seek starts after download.
  import type { MediaKind } from '$lib/features/editor/languageMap'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { platform, type AssetHandle } from '$lib/platform'

  let {
    folderPath,
    filePath,
    kind
  }: {
    folderPath: string
    filePath: string
    kind: MediaKind
  } = $props()

  let assetUrl = $state<string | null>(null)
  let error = $state<string | null>(null)

  $effect(() => {
    const folder = folderPath
    const file = filePath
    error = null
    assetUrl = null

    const controller = new AbortController()
    let handle: AssetHandle | null = null
    platform.assets.load(folder, file, controller.signal).then(
      (loaded) => {
        if (controller.signal.aborted) return loaded.dispose()
        handle = loaded
        assetUrl = loaded.url
      },
      (cause: unknown) => {
        if (!controller.signal.aborted) error = getErrorMessage(cause)
      }
    )
    return () => {
      controller.abort()
      handle?.dispose()
    }
  })

  function onMediaError(event: Event) {
    const target = event.currentTarget
    error = (target instanceof HTMLMediaElement && target.error?.message) || 'The file could not be decoded'
  }
</script>

<div class="flex h-full w-full items-center justify-center overflow-auto bg-ground p-4">
  {#if error !== null}
    <p role="alert" class="text-danger">Could not load media: {error}</p>
  {:else if assetUrl === null}
    <p class="text-muted">Loading media…</p>
  {:else if kind === 'image'}
    <img
      src={assetUrl}
      alt={filePath}
      class="max-h-full max-w-full object-contain"
      draggable="false"
      onerror={onMediaError}
    />
  {:else if kind === 'audio'}
    <audio src={assetUrl} controls class="w-full max-w-xl" onerror={onMediaError}></audio>
  {:else if kind === 'video'}
    <!-- svelte-ignore a11y_media_has_caption -->
    <video src={assetUrl} controls class="max-h-full max-w-full" onerror={onMediaError}></video>
  {/if}
</div>
