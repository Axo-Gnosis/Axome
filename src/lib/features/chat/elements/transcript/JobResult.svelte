<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import * as Message from '$lib/features/chat/elements/message'
  import type { ChatDeliverable } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { getTranscriptRowMemory } from './rowMemory.svelte'

  let {
    item,
    memoryKey,
    tone,
    folderPath,
    sessionId
  }: {
    item: Extract<ChatDeliverable, { kind: 'child' }>
    /** Transcript-unique id for this result, so its expansion survives the row unmounting. */
    memoryKey: string
    tone: 'note' | 'result'
    folderPath: string
    sessionId: string | null
  } = $props()

  const memory = getTranscriptRowMemory()
  const expandedKey = $derived(`job-result:${memoryKey}`)
  const expanded = $derived(memory.get(expandedKey, false))

  const compact = $derived(item.value == null ? '' : JSON.stringify(item.value))
  const pretty = $derived(item.value == null ? '' : JSON.stringify(item.value, null, 2))
  const trimmed = $derived(item.text.trim())
  const showText = $derived(trimmed.length > 0 && trimmed !== compact && trimmed !== pretty)
  const isLong = $derived(trimmed.split('\n').length > 4 || trimmed.length > 280)
  const color = $derived(item.isError ? 'text-danger-bright' : tone === 'note' ? 'text-fg' : 'text-bright')
  // Markdown sets its own size and color (unlayered CSS), so the tone reaches it with `!` like ThinkingBlock.
  const markdownClass = '[&_.markdown-body]:text-sm! [&_.markdown-body]:text-inherit!'
</script>

<div data-slot="job-result" class={cn('flex min-w-0 flex-col gap-2 text-sm', color)}>
  {#if item.value != null}
    <pre class="m-0 max-h-48 overflow-auto rounded bg-ground p-2 font-mono text-xs text-fg">{pretty}</pre>
  {/if}
  {#if showText}
    {#if !expanded && isLong}
      <div class="line-clamp-4 whitespace-pre-wrap">{trimmed}</div>
      <Button variant="text" size="xs" class="self-start px-0" onclick={() => memory.set(expandedKey, true, false)}
        >Show full response</Button
      >
    {:else}
      <Message.Response
        memoryKey={expandedKey}
        text={trimmed}
        streaming={false}
        {folderPath}
        {sessionId}
        class={markdownClass}
      />
      {#if expanded && isLong}
        <Button variant="text" size="xs" class="self-start px-0" onclick={() => memory.set(expandedKey, false, false)}
          >Show less</Button
        >
      {/if}
    {/if}
  {/if}
</div>
