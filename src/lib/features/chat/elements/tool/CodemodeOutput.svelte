<script lang="ts">
  import { formatCount } from '$lib/features/chat/format'
  import type { ToolStep } from '$lib/features/chat/turns'
  import { openLink } from '$lib/features/workbench/links/openLink'
  import { outputLines } from './bashOutput'
  import { parseCodemodeData, splitCodemodeOutput } from './codemodePayload'
  import MoreButton from './MoreButton.svelte'
  import TerminalOutput from './TerminalOutput.svelte'
  import ToolLink from './ToolLink.svelte'

  const PREVIEW_LINES = 12

  let {
    call,
    folderPath,
    sessionId,
    expanded = false,
    onExpand
  }: {
    call: ToolStep
    folderPath: string
    sessionId: string | null
    expanded?: boolean
    onExpand: () => void
  } = $props()

  const data = $derived(parseCodemodeData(call))
  const rawText = $derived(call.output.flatMap((part) => (part.type === 'text' ? [part.text] : [])).join('\n'))
  const parts = $derived(splitCodemodeOutput(rawText, call.status === 'error', data.failure, data.fullOutput))

  const bodyLines = $derived(outputLines(parts.body))
  const hiddenLines = $derived(expanded ? 0 : Math.max(0, bodyLines.length - PREVIEW_LINES))
  const shownBody = $derived(hiddenLines > 0 ? bodyLines.slice(hiddenLines).join('\n') : parts.body)
  const empty = $derived(!parts.body && !parts.errorBlock && !data.fullOutput)
</script>

{#if call.status !== 'writing'}
  {#if call.status === 'running' && empty}
    <div class="bg-ground px-3 py-2 font-mono text-xs text-subtle">Running · No output yet</div>
  {:else if empty}
    <div class="bg-ground px-3 py-2 font-mono text-xs text-subtle">No output</div>
  {:else}
    <TerminalOutput output={call.output}>
      {#if hiddenLines > 0}
        <MoreButton label={formatCount(hiddenLines, 'earlier line')} {onExpand} />
      {/if}
      {#if shownBody}
        <pre class="font-mono text-xs break-words whitespace-pre-wrap text-fg">{shownBody}</pre>
      {/if}
      {#if parts.errorBlock}
        <pre class="font-mono text-xs break-words whitespace-pre-wrap text-danger-bright">{parts.errorBlock}</pre>
      {/if}
      {#if data.fullOutput}
        <ToolLink onclick={() => data.fullOutput && void openLink(data.fullOutput, { folderPath, sessionId })}>
          Open Full Output
        </ToolLink>
      {/if}
    </TerminalOutput>
  {/if}
{/if}
