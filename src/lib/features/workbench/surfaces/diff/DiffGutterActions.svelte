<!--
  @component
  Stage / Unstage / Revert buttons for the hovered diff line. DiffStack mounts it into the
  renderer's gutter slot, which moves it to whichever changed line the pointer is on.
-->

<script lang="ts">
  import { MinusSignIcon, PlusSignIcon, Undo02Icon } from '@hugeicons/core-free-icons'
  import { titleForDiffGitLineAction, type DiffGitLineAction } from '$lib/features/git/diffLineActions'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'

  let { staged, onAction }: { staged: boolean; onAction: (action: DiffGitLineAction) => void } = $props()
</script>

<!-- Native titles: the row hops between lines on every hover, which a portalled tooltip would chase. -->
{#snippet action(kind: DiffGitLineAction, icon: IconData, tone: string)}
  {@const title = titleForDiffGitLineAction(kind)}
  <button
    class="flex size-[1lh] cursor-pointer items-center justify-center rounded-sm hover:brightness-110 focus-visible:shadow-focus-ring focus-visible:outline-none {tone}"
    {title}
    aria-label={title}
    onclick={() => onAction(kind)}
  >
    <Icon {icon} size={14} strokeWidth={2.5} />
  </button>
{/snippet}

<!-- Sits just past the line number, like the renderer's own button; a second action hangs below the line. -->
<div class="relative z-10 -mr-[calc(1lh-1ch)] flex flex-col gap-px">
  {#if staged}
    {@render action('unstage', MinusSignIcon, 'bg-accent text-on-accent')}
  {:else}
    {@render action('stage', PlusSignIcon, 'bg-success text-ground')}
    {@render action('revert', Undo02Icon, 'bg-danger text-ground')}
  {/if}
</div>
