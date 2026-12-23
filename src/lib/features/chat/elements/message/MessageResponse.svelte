<script lang="ts">
  import { onDestroy, untrack } from 'svelte'
  import type { HTMLAttributes } from 'svelte/elements'
  import CodeBlock from '$lib/features/chat/markdown/CodeBlock.svelte'
  import MarkdownRenderer from '$lib/features/chat/markdown/MarkdownRenderer.svelte'
  import { splitMessageBlocksFrom, type MessageSplit } from '$lib/features/chat/markdown/markdownBlocks'
  import { getTranscriptRowMemory } from '../transcript/rowMemory.svelte'
  import { cn } from '$lib/utils/cn'

  let {
    text,
    streaming,
    memoryKey,
    folderPath,
    sessionId,
    class: className,
    ...rest
  }: HTMLAttributes<HTMLDivElement> & {
    text: string
    streaming: boolean
    memoryKey: string
    folderPath?: string
    sessionId?: string | null
  } = $props()

  const memory = getTranscriptRowMemory()
  let sampled = $state(untrack(() => text))
  let timer: ReturnType<typeof setTimeout> | undefined
  const shown = $derived(streaming ? sampled : text)
  // Each sample resumes from the previous split: a streamed reply only appends, so the settled
  // blocks are reused and only the tail is parsed again.
  let split: MessageSplit | null = null
  const blocks = $derived.by(() => {
    split = splitMessageBlocksFrom(shown, split)
    return split.blocks
  })

  $effect(() => {
    const next = text
    if (!streaming) {
      clearTimeout(timer)
      timer = undefined
      sampled = next
    } else if (timer === undefined) {
      // Keep the first deadline: resetting it on every delta would debounce the stream.
      timer = setTimeout(() => {
        sampled = text
        timer = undefined
      }, 100)
    }
  })

  onDestroy(() => clearTimeout(timer))
</script>

<div data-slot="message-response" class={cn('flex flex-col gap-3', className)} {...rest}>
  {#each blocks as block, i (i)}
    {#if block.kind === 'code'}
      {@const key = 'code:' + memoryKey + ':' + i}
      <CodeBlock
        code={block.code}
        lang={block.lang}
        {folderPath}
        {sessionId}
        bind:expanded={
          () => memory.get(key + ':expanded', false), (value) => memory.set(key + ':expanded', value, false)
        }
        bind:wrap={() => memory.get(key + ':wrap', false), (value) => memory.set(key + ':wrap', value, false)}
        bind:raw={() => memory.get(key + ':raw', false), (value) => memory.set(key + ':raw', value, false)}
      />
    {:else}
      <MarkdownRenderer source={block.source} {folderPath} {sessionId} class="p-0" />
    {/if}
  {/each}
</div>
