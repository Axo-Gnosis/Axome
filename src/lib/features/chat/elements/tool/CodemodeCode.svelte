<script lang="ts">
  import type { ThemedToken } from 'shiki'
  import { IconButton } from '$lib/components/ui/button'
  import { formatCount } from '$lib/features/chat/format'
  import { CopyIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { codeTokens } from '$lib/utils/syntaxHighlight'
  import { computeCodeWindow } from './codemodePayload'
  import MoreButton from './MoreButton.svelte'

  let {
    code,
    streaming = false,
    errorLine = null,
    expanded = false,
    onExpand,
    onCollapse
  }: {
    code: string
    streaming?: boolean
    errorLine?: number | null
    expanded?: boolean
    onExpand?: () => void
    onCollapse?: () => void
  } = $props()

  const window = $derived(computeCodeWindow(code, { streaming, expanded, errorLine }))
  let highlighted = $state.raw<{ code: string; tokens: ThemedToken[][] } | null>(null)

  $effect(() => {
    const source = code
    if (!source) {
      highlighted = null
      return
    }
    let cancelled = false
    const delay = streaming ? 120 : 0
    const run = () => {
      void codeTokens(source, 'javascript')
        .then((tokens) => {
          if (!cancelled) highlighted = tokens ? { code: source, tokens } : null
        })
        .catch((cause) => console.warn('Codemode syntax highlighting failed', cause))
    }
    if (delay > 0) {
      const timer = setTimeout(run, delay)
      return () => {
        cancelled = true
        clearTimeout(timer)
      }
    }
    run()
    return () => {
      cancelled = true
    }
  })

  function tokensForLine(lineIndex0: number): ThemedToken[] | null {
    return highlighted?.code === code ? (highlighted.tokens[lineIndex0] ?? null) : null
  }
</script>

<div data-slot="codemode-code" class="flex min-w-0 items-start gap-2 bg-surface px-3 py-2 font-mono text-xs">
  <div class="flex min-w-0 flex-1 flex-col gap-1">
    {#if window.lines.length === 0}
      <span class="text-subtle">{streaming ? '…' : '(empty script)'}</span>
    {:else}
      <div class="min-w-0">
        {#each window.lines as line, offset (window.startLine + offset)}
          {@const lineNum = window.startLine + offset}
          {@const isError = window.clampedErrorLine === lineNum}
          {@const lineTokens = tokensForLine(lineNum - 1)}
          <div class={cn('flex min-w-0 leading-relaxed', isError && '-mx-3 bg-danger-bg px-3')}>
            <span
              class={cn(
                'w-7 shrink-0 pr-3 text-right tabular-nums select-none',
                isError ? 'font-medium text-danger' : 'text-subtle'
              )}>{lineNum}</span
            >
            <code class="min-w-0 flex-1 break-all whitespace-pre-wrap text-fg">
              {#if lineTokens && lineTokens.length > 0}
                {#each lineTokens as token, i (i)}<span style:color={token.color}>{token.content}</span>{/each}
              {:else}
                {line || ' '}
              {/if}
            </code>
          </div>
        {/each}
      </div>
      {#if window.hiddenCount > 0 && onExpand}
        <MoreButton label={formatCount(window.hiddenCount, 'more line')} {onExpand} />
      {:else if expanded && !streaming && window.totalLines > 4 && onCollapse}
        <MoreButton label="show 4 lines" onExpand={onCollapse} />
      {/if}
    {/if}
  </div>
  <IconButton tooltip="Copy Script" class="shrink-0" disabled={!code} onclick={() => void copyToClipboard(code)}>
    <Icon icon={CopyIcon} size={12} />
  </IconButton>
</div>
