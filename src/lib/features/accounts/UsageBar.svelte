<!--
  @component
  UsageBar — horizontal meter bar shared by AccountsView and SubscriptionsApplet.
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import type { UsageTone } from './format'

  let {
    used,
    tone = 'normal',
    class: className
  }: {
    used: number | null
    tone?: UsageTone
    class?: string
  } = $props()

  const fillTone: Record<UsageTone, string> = {
    normal: 'bg-accent',
    warning: 'bg-warning',
    danger: 'bg-danger'
  }

  let widthPct = $derived(used === null ? 0 : Math.max(0, Math.min(100, used * 100)))
</script>

<div class={cn('relative h-1.5 overflow-hidden rounded-full bg-raised', className)}>
  <span class="absolute inset-y-0 left-0 rounded-full {fillTone[tone]}" style:width="{widthPct}%"></span>
</div>
