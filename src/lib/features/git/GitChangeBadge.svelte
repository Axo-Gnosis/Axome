<!--
  @component
  GitChangeBadge — the one trailing mark of a changed-file row: the net line change (`+297`, `-3`)
  when there is one, else the status letter. A deleted file always shows its letter.
-->
<script lang="ts">
  import { NetLineChange } from '$lib/components/ui/net-line-change'
  import GitStatusBadge from '$lib/features/git/GitStatusBadge.svelte'
  import { gitStatusKind } from '$lib/features/git/gitStatus'

  let {
    status,
    additions,
    deletions
  }: {
    /** A status kind (`modified`) or git porcelain code (`M`). */
    status: string
    additions: number | null
    deletions: number | null
  } = $props()

  const deleted = $derived(gitStatusKind(status) === 'deleted')
</script>

{#if !deleted && (additions != null || deletions != null)}
  <NetLineChange added={additions ?? 0} removed={deletions ?? 0}>
    {#snippet fallback()}<GitStatusBadge {status} />{/snippet}
  </NetLineChange>
{:else}
  <GitStatusBadge {status} />
{/if}
