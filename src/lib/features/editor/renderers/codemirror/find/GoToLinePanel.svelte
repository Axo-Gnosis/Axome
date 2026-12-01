<!--
  @component
  Go to Line for CodeMirror editors: `line` or `line:column`, floated top right by the editor theme.
-->
<script lang="ts">
  import type { EditorView } from '@codemirror/view'
  import { onMount } from 'svelte'
  import { Input } from '$lib/components/ui/input'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import { revealTarget } from '../core/reveal'

  let { view, close }: { view: EditorView; close: () => void } = $props()

  let input = $state<HTMLInputElement | null>(null)
  let value = $state('')

  function onKeydown(event: KeyboardEvent) {
    const key = logicalKey(event)
    if (key === 'Escape') {
      event.preventDefault()
      close()
      return
    }
    if (key !== 'Enter') return
    event.preventDefault()
    const match = /^(\d+)(?::(\d+))?$/.exec(value.trim())
    if (!match) return
    revealTarget(view, { kind: 'position', lineNumber: Number(match[1]), column: match[2] ? Number(match[2]) : 1 })
    close()
  }

  onMount(() => input?.focus())
</script>

<div data-slot="go-to-line-panel" class="p-1 text-sm">
  <Input
    bind:ref={input}
    bind:value
    placeholder="Line[:Column]"
    aria-label="Go to Line"
    class="h-6 w-56 py-0 font-mono text-sm"
    onkeydown={onKeydown}
  />
</div>
