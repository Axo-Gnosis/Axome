<!--
  @component
  ReceiptRow — a coordination receipt that names no known job (running, failed, a note to
  the parent, a wait on several jobs, a mode change). Not expandable.
-->

<script lang="ts">
  import { Chip } from '$lib/components/ui/chip'
  import { firstLine, formatDuration } from '$lib/features/chat/format'
  import type { ToolStep } from '$lib/features/chat/turns'
  import type { ChatBoardScope, ChatContent } from '$lib/types/backend'
  import { Clock01Icon, InfoIcon, Navigation03Icon, UserGroupIcon } from '@hugeicons/core-free-icons'
  import { record } from '$lib/utils/record'
  import { killReceipt, sendReceipt, spawnReceipt, waitReceipt } from '../tool/receipt'
  import JobRef from './JobRef.svelte'
  import type { StatusTone } from '$lib/components/ui/status-dot'
  import RailRow from './RailRow.svelte'

  let { call, onOpenJob }: { call: ToolStep; onOpenJob?: (ref?: string) => void } = $props()

  const args = $derived(record(call.arguments))
  const failed = $derived(call.status === 'error')
  const running = $derived(call.status === 'running' || call.status === 'writing')
  const outputText = $derived(
    call.output
      .flatMap((part: ChatContent) => (part.type === 'text' ? [part.text] : []))
      .join(' ')
      .trim()
  )
  const icon = $derived(
    call.name === 'wait'
      ? Clock01Icon
      : call.name === 'send'
        ? Navigation03Icon
        : call.name === 'enter_mode'
          ? InfoIcon
          : UserGroupIcon
  )
  const spawned = $derived(call.name === 'spawn' ? spawnReceipt(call.details) : null)
  const waited = $derived(call.name === 'wait' ? waitReceipt(call.details) : null)
  const sent = $derived(call.name === 'send' ? sendReceipt(call.details) : null)
  const killed = $derived(call.name === 'kill' ? killReceipt(call.details) : null)
  const message = $derived(typeof args.message === 'string' ? args.message : '')
  const taskLine = $derived(firstLine(args.task))

  function roomLabel(scope: ChatBoardScope): string {
    return scope.kind === 'board' ? '# board' : `# ${scope.name || scope.teamId}`
  }

  const row = $derived.by((): { verb: string; tone: StatusTone } => {
    switch (call.name) {
      case 'spawn':
        if (failed) return { verb: 'Spawn failed', tone: 'danger' }
        return running ? { verb: 'Spawning', tone: 'working' } : { verb: 'Spawned', tone: 'idle' }
      case 'send': {
        if (failed) return { verb: 'Send failed', tone: 'danger' }
        if (running) return { verb: 'Sending', tone: 'working' }
        if (!sent) return { verb: 'Sent', tone: 'idle' }
        if (sent.held) return { verb: 'Held', tone: 'idle' }
        if (sent.scope.kind === 'board' && sent.to === 'parent') return { verb: 'Sent to parent', tone: 'idle' }
        if (sent.scope.kind === 'board' && sent.to !== 'all') {
          switch (sent.deliveries[0]?.status.kind) {
            case 'queuedAfterTurn':
              return { verb: 'Queued for', tone: 'idle' }
            case 'skippedIdle':
              return { verb: 'Skipped (idle)', tone: 'idle' }
            case 'skippedStopped':
              return { verb: 'Skipped (stopped)', tone: 'idle' }
            case 'skippedUnsupported':
              return { verb: 'Skipped (unsupported)', tone: 'idle' }
            case 'dropped':
              return { verb: 'Dropped for', tone: 'idle' }
            default:
              return { verb: 'Sent to', tone: 'idle' }
          }
        }
        return { verb: sent.deliveries.length === 0 ? 'Logged to' : 'Posted to', tone: 'idle' }
      }
      case 'wait':
        if (running) return { verb: 'Waiting', tone: 'working' }
        if (failed) return { verb: 'Wait failed', tone: 'danger' }
        switch (waited?.reason) {
          case 'results':
            return { verb: 'Waited for', tone: 'idle' }
          case 'mail':
            return { verb: 'Wait ended', tone: 'idle' }
          case 'interrupted':
            return { verb: 'Wait interrupted', tone: 'idle' }
          case 'idle':
            return { verb: 'Nothing was running', tone: 'idle' }
          default:
            return { verb: 'Waited', tone: 'idle' }
        }
      case 'kill':
        if (failed) return { verb: 'Stop failed', tone: 'danger' }
        return { verb: killed?.stopping === false ? 'Already stopped' : 'Stopping', tone: 'idle' }
      case 'enter_mode':
        return { verb: 'Entered mode', tone: 'idle' }
      default:
        return { verb: call.name, tone: failed ? 'danger' : 'idle' }
    }
  })
</script>

{#snippet target()}
  <span class="flex min-w-0 items-center gap-1.5">
    {#if failed}
      <span class="min-w-0 truncate">{outputText}</span>
    {:else if call.name === 'spawn'}
      {#if !running && spawned?.kind === 'child'}
        <JobRef ref={spawned.job} onOpen={onOpenJob} />
      {:else if !running && spawned?.kind === 'team'}
        {#each spawned.members as [, job] (job)}<JobRef ref={job} onOpen={onOpenJob} />{/each}
      {/if}
      {#if taskLine}<span class="min-w-0 truncate">{taskLine}</span>{/if}
    {:else if call.name === 'send'}
      {#if sent?.held}
        <Chip class="font-mono text-xs">{roomLabel(sent.scope)}</Chip>
        {#if message}<span class="min-w-0 truncate">{message}</span>{/if}
      {:else if sent?.scope.kind === 'board' && sent.to === 'parent'}
        {#if message}<span class="min-w-0 truncate">{message}</span>{/if}
      {:else if sent && (sent.scope.kind === 'team' || sent.to === 'all')}
        <Chip class="font-mono text-xs">{roomLabel(sent.scope)}</Chip>
        {#if sent.scope.kind === 'team' && sent.to && sent.to !== 'all'}
          <JobRef ref={sent.to} member onOpen={onOpenJob} />
        {/if}
        {#if message}<span class="min-w-0 truncate">{message}</span>{/if}
      {:else}
        {@const to = sent?.to ?? (typeof args.to === 'string' ? args.to : '')}
        {#if to}<JobRef ref={to} member onOpen={onOpenJob} />{/if}
        {#if message}<span class="min-w-0 truncate">{message}</span>{/if}
      {/if}
    {:else if call.name === 'wait'}
      {#if running}
        <span class="truncate">for background work</span>
      {:else if waited?.reason === 'results'}
        {#each waited.jobs as ref, idx (idx)}<JobRef {ref} onOpen={onOpenJob} />{/each}
      {:else if waited?.reason === 'mail'}
        <span class="truncate">mail arrived</span>
      {:else if waited?.reason === 'interrupted'}
        <span class="truncate">by a new message</span>
      {:else if !waited}
        <span class="min-w-0 truncate">{outputText}</span>
      {/if}
    {:else if call.name === 'kill'}
      {@const id = killed?.id ?? (typeof args.id === 'string' ? args.id : '')}
      {#if id}<JobRef ref={id} onOpen={onOpenJob} />{/if}
    {:else if call.name === 'enter_mode'}
      <Chip class="font-mono text-xs">{typeof args.mode === 'string' ? args.mode : ''}</Chip>
    {/if}
  </span>
{/snippet}

{#snippet aside()}
  {#if sent && !sent.held && sent.seq !== null}
    <span class="tabular-nums">#{sent.seq}</span>
  {:else if waited?.reason === 'results' && call.result?.durationMs != null}
    <span class="tabular-nums">{formatDuration(call.result.durationMs)}</span>
  {/if}
{/snippet}

<RailRow {icon} tone={row.tone} viewId={call.id} verb={row.verb} {target} {aside} />
