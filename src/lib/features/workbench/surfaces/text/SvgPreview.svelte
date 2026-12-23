<!--
  @component
  The picture an SVG text tab draws from the file's current text buffer.

  @param onsource - shows the tab's source; called when something reveals a line of the file
-->
<script lang="ts">
  import { onMount } from 'svelte'
  import {
    registerMountedTextSurface,
    revealTextTab,
    takePendingTextReveal,
    unregisterMountedTextSurface,
    type MountedTextSurfaceController,
    type TextRevealTarget
  } from '$lib/features/workbench/surfaces/text/buffers.svelte'

  let {
    tabId,
    name,
    value,
    onsource
  }: {
    tabId: string
    name: string
    value: string
    onsource: () => void
  } = $props()

  let url = $state<string | null>(null)
  let failed = $state(false)
  let ratio = $state<number | null>(null)

  // An image document: scripts and remote resources never run or load.
  $effect(() => {
    const next = URL.createObjectURL(new Blob([value], { type: 'image/svg+xml' }))
    url = next
    failed = false
    return () => URL.revokeObjectURL(next)
  })

  onMount(() => {
    const controller: MountedTextSurfaceController = { focus: () => {}, reveal: showSource }
    function showSource(target: TextRevealTarget) {
      // Without a mounted controller the target waits for the source editor.
      unregisterMountedTextSurface(tabId, controller)
      revealTextTab(tabId, target)
      onsource()
    }
    registerMountedTextSurface(tabId, controller)
    const pending = takePendingTextReveal(tabId)
    if (pending) showSource(pending)

    return () => unregisterMountedTextSurface(tabId, controller)
  })

  function onload(event: Event) {
    const { naturalWidth, naturalHeight } = event.currentTarget as HTMLImageElement
    ratio = naturalWidth && naturalHeight ? naturalWidth / naturalHeight : null
  }
</script>

<div class="flex h-full w-full items-center justify-center bg-ground p-4">
  {#if failed}
    <p role="alert" class="text-base text-danger">Could not draw this SVG. Check its markup in Source.</p>
  {:else if url}
    <div class="[container-type:size] flex h-full w-full items-center justify-center">
      <!-- Mid-tone squares keep both black and white artwork visible through transparency. -->
      <img
        src={url}
        alt={name}
        draggable="false"
        class="h-auto max-h-full max-w-full bg-[repeating-conic-gradient(var(--color-subtle)_0_25%,var(--color-muted)_0_50%)] bg-size-[16px_16px] object-contain"
        style:aspect-ratio={ratio}
        style:width={ratio === null ? '100%' : `min(100cqw, 100cqh * ${ratio})`}
        {onload}
        onerror={() => (failed = true)}
      />
    </div>
  {/if}
</div>
