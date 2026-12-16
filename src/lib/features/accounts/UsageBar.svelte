<!--
  @component
  UsageBar — horizontal meter bar shared by UsageLimitRow and SubscriptionsApplet.
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import type { UsageTone } from './format'

  let {
    used,
    tone = 'normal',
    thick = false,
    markAt = null,
    class: className
  }: {
    used: number | null
    tone?: UsageTone
    /** The taller bar of full usage rows; any usage shows at least a dot. */
    thick?: boolean
    /** Percent at which to draw a threshold tick across the bar. */
    markAt?: number | null
    class?: string
  } = $props()

  const fillTone: Record<UsageTone, string> = {
    normal: 'bg-accent',
    warning: 'bg-warning',
    danger: 'bg-danger'
  }

  let widthPct = $derived(used === null ? 0 : Math.max(0, Math.min(100, used * 100)))
</script>

<div class={cn('relative rounded-full bg-raised', thick ? 'h-2' : 'h-1.5', className)}>
  {#if widthPct > 0}
    <span
      class={['absolute inset-y-0 left-0 rounded-full', fillTone[tone], thick && 'min-w-2']}
      style:width="{widthPct}%"
    ></span>
  {/if}
  {#if markAt !== null && markAt > 0 && markAt < 100}
    <span class="absolute -inset-y-1 w-0.5 rounded-full bg-muted" style:left="{markAt}%"></span>
  {/if}
</div>
