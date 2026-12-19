<!--
  @component
  GitCommitList: shares one commit tooltip and one commit context menu across
  every GitCommitRow inside it, so long lists don't mount a Root per row.

  @param folderPath - repository for commit actions.
  @param commits - commits rendered inside; resolves the right-clicked row.
  @param details - commit detail cache shared by hover, expand and copy.
  @param class - classes for the wrapping element (defaults to `contents`).
-->

<script lang="ts" module>
  import type { GraphCommit } from '$lib/types/backend'
  import * as Tooltip from '$lib/components/ui/tooltip'

  export type CommitTooltipPayload = { commit: GraphCommit; graphColor: string }
  export type CommitTooltipTether = ReturnType<typeof Tooltip.createTether<CommitTooltipPayload>>
</script>

<script lang="ts">
  import type { Snippet } from 'svelte'
  import type { CommitDetails } from './commitDetails'
  import CommitTooltip from '$lib/features/git/CommitTooltip.svelte'
  import GitCommitContextMenu from '$lib/features/git/GitCommitContextMenu.svelte'

  let {
    folderPath,
    commits,
    details,
    class: className = 'contents',
    children: content
  }: {
    folderPath: string
    commits: GraphCommit[]
    details: CommitDetails
    class?: string
    children: Snippet<[CommitTooltipTether]>
  } = $props()

  const tether = Tooltip.createTether<CommitTooltipPayload>()
</script>

<GitCommitContextMenu {folderPath} {details} resolve={(hash) => commits.find((c) => c.hash === hash)} class={className}>
  {@render content(tether)}
</GitCommitContextMenu>

<Tooltip.Root {tether}>
  {#snippet children({ payload })}
    <!-- Keep the last payload bound to its portal until teardown. A virtual
         trigger can disappear while the pointer is still inside the list. -->
    {#each payload ? [payload] : [] as { commit, graphColor } (commit.hash)}
      <Tooltip.Content class="max-w-135" sideOffset={6} side="right" align="center">
        <CommitTooltip {commit} detail={details.get(commit.hash)} {graphColor} />
      </Tooltip.Content>
    {/each}
  {/snippet}
</Tooltip.Root>
