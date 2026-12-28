<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { chipVariants } from '$lib/components/ui/chip'
  import type { ToolStep } from '$lib/features/chat/turns'
  import { openOwnedPath } from '$lib/features/workbench/links/openLink'
  import type { ChatReview } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { record } from '$lib/utils/record'

  let {
    call,
    review,
    accepted,
    folderPath,
    sessionId,
    onOpenPlan
  }: {
    call: ToolStep
    /** The live review this `yield` submitted, if it is still pending. */
    review?: ChatReview
    /** The value the user accepted, recorded on the mode change it ended. */
    accepted?: unknown
    folderPath: string
    sessionId: string | null
    onOpenPlan?: () => void
  } = $props()

  const details = $derived(record(call.details))
  const refusal = $derived.by(() => {
    const first = call.output.find((block) => block.type === 'text')
    return first?.type === 'text' ? first.text : ''
  })
</script>

{#snippet savedChip(saved: unknown)}
  {#if typeof saved === 'string' && saved}
    <button
      type="button"
      class={cn(
        chipVariants(),
        'min-w-0 cursor-pointer truncate font-mono text-xs hover:bg-fg/15 hover:text-bright focus-visible:shadow-focus-ring focus-visible:outline-none'
      )}
      title={saved}
      onclick={() => void openOwnedPath(saved, undefined, { folderPath, sessionId })}>{saved}</button
    >
  {/if}
{/snippet}

<!-- A submitted yield stays pending until the user decides; an accepted one reads its value from the mode change. -->
<div data-slot="yield-receipt" class="flex min-w-0 items-center gap-2 text-sm text-muted">
  {#if call.status === 'error'}
    <!-- A refused yield (invalid arguments, a taken plan name) submitted nothing. -->
    <span class="shrink-0">Result refused</span>
    {#if refusal}
      <span class="truncate" title={refusal}>{refusal}</span>
    {/if}
  {:else if review?.plan}
    <span class="truncate">Plan ready for review</span>
    {#if onOpenPlan}
      <Button type="button" size="xs" onclick={onOpenPlan}>Open Plan</Button>
    {/if}
  {:else if review}
    <span class="truncate">Awaiting review · {review.mode}</span>
  {:else if accepted !== undefined && typeof details.mode === 'string'}
    <span class="truncate">{`${details.mode} result · accepted`}</span>
    {@render savedChip(record(accepted).file)}
  {:else if typeof details.mode === 'string'}
    <!-- An unreviewed yield records its outcome and value on itself; a superseded submission shows its mode only. -->
    {@const outcome = details.outcome !== 'submitted' && typeof details.outcome === 'string' ? details.outcome : null}
    <span class="truncate">{`${details.mode} result${outcome ? ` · ${outcome}` : ''}`}</span>
    {@render savedChip(details.outcome === 'accepted' ? record(details.result).file : undefined)}
  {:else}
    <span class="truncate">Yielded result</span>
  {/if}
</div>
