<script lang="ts">
  import FileEditor from '$lib/features/workbench/surfaces/text/FileEditor.svelte'
  import type { TextTab } from '$lib/features/workbench/model'

  let { tab }: { tab: TextTab | null } = $props()

  // Keep the concrete tab through teardown, when the active selection can already be null.
  let renderedTab = $state.raw<TextTab | null>(null)
  $effect.pre(() => {
    if (tab) renderedTab = tab
  })
</script>

{#if renderedTab}
  {#key renderedTab}
    <FileEditor tab={renderedTab} />
  {/key}
{/if}
