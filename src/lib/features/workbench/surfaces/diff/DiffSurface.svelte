<script lang="ts">
  import WorkingDiffView from '$lib/features/workbench/surfaces/diff/WorkingDiffView.svelte'
  import CommitDiffView from '$lib/features/workbench/surfaces/diff/CommitDiffView.svelte'
  import StashDiffView from '$lib/features/workbench/surfaces/diff/StashDiffView.svelte'
  import RangeDiffView from '$lib/features/workbench/surfaces/diff/RangeDiffView.svelte'
  import CompareDiffView from '$lib/features/workbench/surfaces/diff/CompareDiffView.svelte'
  import TurnDiffView from '$lib/features/workbench/surfaces/diff/TurnDiffView.svelte'
  import type { DiffTab } from '$lib/features/workbench/model'

  let {
    tab = null,
    folderPath
  }: {
    tab: DiffTab | null
    folderPath: string
  } = $props()

  // Preview tabs can keep their ID when the source changes. Remount the
  // viewer (and its relative-path cache) for each tab and source, but keep
  // the working viewer mounted when only the requested reveal changes.
  const tabId = $derived(tab?.id)
  const sourceKey = $derived.by(() => {
    const source = tab?.source
    return source?.kind === 'working' ? JSON.stringify([source.staged, source.scopePath]) : source
  })
</script>

{#key [tabId, folderPath, sourceKey]}
  {#if tab?.source.kind === 'commit'}
    <CommitDiffView commitHash={tab.source.commitHash} {folderPath} initialFile={tab.initialFile} />
  {:else if tab?.source.kind === 'working'}
    <WorkingDiffView
      {folderPath}
      staged={tab.source.staged}
      scopePath={tab.source.scopePath}
      initialFile={tab.initialFile}
      revealNonce={tab.source.revealNonce}
    />
  {:else if tab?.source.kind === 'stash'}
    <StashDiffView stashIndex={tab.source.stashIndex} {folderPath} initialFile={tab.initialFile} />
  {:else if tab?.source.kind === 'range'}
    <RangeDiffView
      {folderPath}
      base={tab.source.base}
      baseLabel={tab.source.baseLabel}
      target={tab.source.target}
      targetLabel={tab.source.targetLabel}
      initialFile={tab.initialFile}
    />
  {:else if tab?.source.kind === 'compare'}
    <CompareDiffView {folderPath} left={tab.source.left} right={tab.source.right} />
  {:else if tab?.source.kind === 'turn'}
    <TurnDiffView source={tab.source} {folderPath} initialFile={tab.initialFile} />
  {/if}
{/key}
