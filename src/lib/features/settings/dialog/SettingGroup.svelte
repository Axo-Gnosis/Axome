<!--
  @component
  SettingGroup — settings that only matter while the switch above them is on.
  Indented under that row; inert and dimmed while `disabled`.

  @param disabled - the controlling setting is off
-->

<script lang="ts">
  import type { Snippet } from 'svelte'

  let { disabled = false, children }: { disabled?: boolean; children: Snippet } = $props()
</script>

<div
  data-slot="setting-group"
  inert={disabled}
  class={['ml-1.5 flex flex-col gap-5 border-l border-edge pl-4', disabled && 'opacity-50']}
>
  {@render children()}
</div>
