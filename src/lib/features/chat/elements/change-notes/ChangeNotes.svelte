<!--
  @component
  ChangeNotes — the marks of one changed-file row: how it was changed and why it has no diff.
-->
<script lang="ts">
  import { changeNote } from '$lib/features/chat/changes'
  import type { ChatFileChange } from '$lib/types/backend'

  let { file }: { file: ChatFileChange } = $props()

  const note = $derived(changeNote(file))
</script>

{#if file.observed}
  <span class="shrink-0 text-2xs text-subtle" title="Includes changes made by a command">cmd</span>
{/if}
{#if file.unfinished}<span class="shrink-0 text-2xs text-warning">unfinished call</span>{/if}
{#if file.discontinuous}
  <span
    class="shrink-0 text-2xs text-warning"
    title="This chat's recorded changes to the file don't connect: it may also have changed in between">gapped</span
  >
{/if}
{#if note === 'binary'}
  <span class="shrink-0 text-2xs text-subtle">binary</span>
{:else if note === 'tooLarge'}
  <span class="shrink-0 text-2xs text-subtle">&gt;4 MiB</span>
{:else if note === 'noDiff'}
  <span class="shrink-0 text-2xs text-subtle" title="Changed by a command; the earlier version wasn't saved"
    >no diff</span
  >
{/if}
