<!--
  @component
  NoteBody. A note's message at rest: text, checklist lines as checkboxes (a checked line is struck
  through and muted), and chips that open what they point at.
-->

<script lang="ts">
  import { Checkbox } from '$lib/components/ui/checkbox'
  import PartChip from '$lib/features/chat/parts/PartChip.svelte'
  import { segments } from '$lib/features/chat/parts/checklist'
  import type { ChatPart } from '$lib/types/backend'

  let {
    folderPath,
    parts,
    disabled = false,
    onToggle
  }: { folderPath: string; parts: ChatPart[]; disabled?: boolean; onToggle: (index: number) => void } = $props()

  // Each segment with whether it sits on a checked line, so the line's text can be struck through.
  const rows = $derived.by(() => {
    let checked = false
    return segments(parts).map((segment) => {
      if (segment.kind === 'check') checked = segment.checked
      const row = { segment, checked }
      if (segment.kind === 'text' && segment.text.includes('\n')) checked = false
      return row
    })
  })
  const owner = $derived({ folderPath, sessionId: null })
</script>

<div class="text-sm leading-relaxed break-words whitespace-pre-wrap text-fg">
  {#each rows as { segment, checked }, index (index)}{#if segment.kind === 'check'}<span
        class="me-1.5 inline-flex align-middle"
        ><Checkbox
          checked={segment.checked}
          {disabled}
          aria-label="Done"
          onCheckedChange={() => onToggle(segment.index)}
        /></span
      >{:else if segment.kind === 'part'}<PartChip part={segment.part} {owner} interactive />{:else if checked}{@const [
        line,
        ...rest
      ] = segment.text.split('\n')}<span class="text-subtle line-through">{line}</span>{rest.length
        ? '\n' + rest.join('\n')
        : ''}{:else}{segment.text}{/if}{/each}
</div>
