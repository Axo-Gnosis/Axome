<!--
  @component
  BoardMessage — one chronological Agent Board entry styled like the chat transcript.
-->

<script lang="ts">
  import { IconButton } from '$lib/components/ui/button'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { formatClock } from '$lib/features/chat/format'
  import MarkdownRenderer from '$lib/features/chat/markdown/MarkdownRenderer.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatBoardMessage } from '$lib/types/backend'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { ArrowTurnBackwardIcon, ArrowUpRight01Icon, CopyIcon } from '@hugeicons/core-free-icons'
  import { isLongText, kindBadge, replyTargetFor, speakerColor, targetLabel } from './boardFeed'

  let {
    msg,
    folderPath,
    rootSessionId,
    receipt,
    expanded,
    readOnly,
    folderGone,
    onToggleExpand,
    onReply,
    onOpenAgent
  }: {
    msg: ChatBoardMessage
    folderPath: string
    rootSessionId: string | null
    receipt: string | null
    expanded: boolean
    readOnly: boolean
    folderGone: boolean
    onToggleExpand: (id: string) => void
    onReply: (id: string, label: string) => void
    onOpenAgent: (sessionId: string, label: string) => void
  } = $props()

  const badge = $derived(kindBadge(msg.kind))
  const target = $derived(targetLabel(msg))
  const reply = $derived(replyTargetFor(msg, rootSessionId))
  const long = $derived(isLongText(msg.text))
  const senderAgent = $derived(msg.from.kind === 'agent' && msg.from.sessionId !== rootSessionId ? msg.from : null)
  const canReply = $derived(!!(reply && !readOnly && !folderGone))

  function handleCollapsedBodyClick(e: MouseEvent) {
    if (e.target instanceof Element && e.target.closest('a, button')) return
    onToggleExpand(msg.id)
  }
</script>

{#if msg.from.kind === 'user'}
  <article class="flex min-w-0 flex-col items-end gap-1">
    <div class="flex max-w-full items-center gap-1 font-mono text-2xs text-subtle">
      <span>to</span>
      <span class="truncate text-muted" title={target}>{target}</span>
    </div>
    <div class="max-w-5/6 min-w-0 rounded-lg border border-edge bg-surface px-3 py-2">
      <div class="text-sm leading-relaxed break-words whitespace-pre-wrap text-fg">{msg.text}</div>
    </div>
    <div class="flex min-h-5 flex-wrap items-center justify-end gap-1.5 text-2xs text-subtle">
      {#if msg.seq > 0}
        <span class="font-mono tabular-nums">#{msg.seq}</span>
        <span>·</span>
      {/if}
      <span class="font-mono tabular-nums">{formatClock(msg.atMs)}</span>
      {#if receipt}
        <span class="font-mono">· {receipt}</span>
      {/if}
      <IconButton size="sm" class="text-subtle" tooltip="Copy" onclick={() => void copyToClipboard(msg.text)}>
        <Icon icon={CopyIcon} size={13} />
      </IconButton>
    </div>
  </article>
{:else}
  <article class="flex min-w-0 flex-col gap-1.5">
    <!-- Speaker kicker -->
    <div class="flex min-w-0 items-center gap-1.5 text-2xs">
      {#if senderAgent}
        <button
          type="button"
          class={cn(
            'shrink-0 cursor-pointer font-mono font-semibold hover:underline focus-visible:shadow-focus-ring focus-visible:outline-none',
            speakerColor(senderAgent.sessionId)
          )}
          title="Open {senderAgent.label} side chat"
          onclick={() => onOpenAgent(senderAgent.sessionId, senderAgent.label)}
        >
          {senderAgent.label}
        </button>
      {:else}
        <span class="shrink-0 font-mono font-semibold text-bright">{msg.from.label}</span>
      {/if}

      <span class="shrink-0 text-subtle" aria-hidden="true">→</span>
      <span class="min-w-0 truncate font-mono text-muted" title={target}>{target}</span>

      {#if badge}
        <span class={cn('shrink-0 rounded-sm px-1 py-0.5 font-mono text-2xs leading-none', badge.cls)}>
          {badge.label}
        </span>
      {/if}

      {#if long}
        <button
          type="button"
          aria-expanded={expanded}
          class="inline-flex shrink-0 cursor-pointer items-center gap-0.5 font-mono text-2xs text-subtle transition-colors hover:text-muted focus-visible:shadow-focus-ring focus-visible:outline-none"
          onclick={() => onToggleExpand(msg.id)}
        >
          <span>{expanded ? 'Show less' : 'Show more'}</span>
          <DisclosureChevron open={expanded} size={11} />
        </button>
      {/if}
    </div>

    <!-- Markdown body directly on ground -->
    {#if long && !expanded}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div
        class="max-h-24 min-w-0 cursor-pointer overflow-hidden break-words mask-b-from-60% mask-b-to-100%"
        onclick={handleCollapsedBodyClick}
      >
        <MarkdownRenderer source={msg.text} {folderPath} sessionId={rootSessionId} class="markdown-compact p-0" />
      </div>
    {:else}
      <div class="min-w-0 break-words">
        <MarkdownRenderer source={msg.text} {folderPath} sessionId={rootSessionId} class="markdown-compact p-0" />
      </div>
    {/if}

    <!-- AgentBlock-style quiet footer: all left-aligned (icons, #seq · time) -->
    <div class="flex min-h-5 max-w-full flex-wrap items-center gap-0.5 self-start text-subtle">
      {#if canReply && reply}
        <IconButton
          size="sm"
          class="shrink-0 text-subtle"
          tooltip="Target {reply.label} in composer"
          onclick={() => onReply(reply.id, reply.label)}
        >
          <Icon icon={ArrowTurnBackwardIcon} size={13} />
        </IconButton>
      {/if}
      {#if senderAgent}
        <IconButton
          size="sm"
          class="shrink-0 text-subtle"
          tooltip="Open {senderAgent.label} side chat"
          onclick={() => onOpenAgent(senderAgent.sessionId, senderAgent.label)}
        >
          <Icon icon={ArrowUpRight01Icon} size={13} />
        </IconButton>
      {/if}
      <IconButton size="sm" class="shrink-0 text-subtle" tooltip="Copy" onclick={() => void copyToClipboard(msg.text)}>
        <Icon icon={CopyIcon} size={13} />
      </IconButton>

      <span class="ml-1.5 shrink-0 font-mono text-2xs text-subtle tabular-nums">
        {#if msg.seq > 0}#{msg.seq} · {/if}{formatClock(msg.atMs)}
      </span>
    </div>
  </article>
{/if}
