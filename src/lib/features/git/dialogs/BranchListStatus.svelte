<!--
  @component
  BranchListStatus: why a branch dialog's choices are held back — the fresh list is still loading,
  or its read failed (with a retry). Renders nothing once the list is usable.
-->

<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import * as branches from '$lib/features/git/branches.svelte'
  import DialogError from '$lib/features/git/dialogs/DialogError.svelte'

  let { folderPath }: { folderPath: string } = $props()

  let retrying = $state(false)
  let error = $derived(branches.branchListError(folderPath))

  async function retry() {
    retrying = true
    try {
      await branches.loadFor(folderPath, { autoFetch: false })
    } finally {
      retrying = false
    }
  }
</script>

{#if error && !retrying}
  <div class="flex items-center gap-2">
    <DialogError message={`Couldn't load branches: ${error}`} />
    <Button type="button" size="sm" variant="ghost" onclick={() => void retry()}>Retry</Button>
  </div>
{:else if !branches.hasBranchList(folderPath)}
  <p class="text-2xs text-subtle" role="status">Loading branches…</p>
{/if}
