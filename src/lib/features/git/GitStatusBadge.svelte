<!--
  @component
  GitStatusBadge — colored status letter for a changed file (A, M, D, R, C, ?, U), from git or a chat.
-->

<script lang="ts">
  import { gitStatusMeta } from '$lib/features/git/gitStatus'
  import { cn } from '$lib/utils/cn'

  let { status, class: className }: { status: string; class?: string } = $props()
  let meta = $derived(gitStatusMeta(status))
</script>

<span class={cn('shrink-0 pr-2 text-center font-mono font-bold', meta.color, className)} title={meta.label}>
  {meta.letter}
</span>
