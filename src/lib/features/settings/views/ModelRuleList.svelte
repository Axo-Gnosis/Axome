<!--
  @component
  ModelRuleList — one side (Allow or Block) of a model rule scope: its saved regexes with
  host-counted matches, and a draft input that adds one. The host validates and counts every
  pattern (Rust regex syntax); a save the host rejects keeps the draft.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoModelRuleOp, AxoModelRulePreview, AxoModelRuleSide } from '$lib/types/backend'
  import { Cancel01Icon } from '@hugeicons/core-free-icons'

  let {
    host,
    side,
    label,
    description,
    placeholder,
    entries,
    provider,
    providers,
    corpus,
    total,
    disabled = false,
    onEdit
  }: {
    host: string | null
    side: AxoModelRuleSide
    label: string
    description: string
    placeholder: string
    /** Saved patterns as last read, duplicates from hand edits included. */
    entries: readonly string[]
    /** The provider whose bare model ids are matched; null matches the selectors of `providers`. */
    provider: string | null
    providers: readonly string[]
    /** Changes identity whenever the matched models may have changed; previews then recount. */
    corpus: unknown
    /** How many models the previews count over, when known. */
    total: number | null
    disabled?: boolean
    /** Saves one edit; resolves to why it was rejected, or null once saved. */
    onEdit: (op: AxoModelRuleOp, pattern: string) => Promise<string | null>
  } = $props()

  const PREVIEW_DELAY_MS = 250

  let draft = $state('')
  let pending = $state(false)
  let failure = $state<string | null>(null)

  const text = $derived(draft.trim())
  const duplicate = $derived(text !== '' && entries.includes(text))

  // Occurrence-numbered keys: a hand-edited file can list the same pattern twice.
  const rows = $derived.by(() => {
    const copies = new Map<string, number>()
    for (const pattern of entries) copies.set(pattern, (copies.get(pattern) ?? 0) + 1)
    const seen = new Map<string, number>()
    return entries.map((pattern) => {
      const occurrence = (seen.get(pattern) ?? 0) + 1
      seen.set(pattern, occurrence)
      return { pattern, key: `${occurrence}\u0000${pattern}`, copies: copies.get(pattern) ?? 1 }
    })
  })

  interface PatternPreview {
    error: string | null
    /** Null when invalid. */
    matches: number | null
  }

  /** Counts for the saved patterns and the models any of them matches. */
  let saved = $state.raw<{ byPattern: Map<string, PatternPreview>; union: number } | null>(null)
  let draftPreview = $state.raw<(PatternPreview & { text: string }) | null>(null)

  /**
   * Asks the host to check `patterns` after a pause, handing the result to `apply` unless the
   * text, scope or models changed first (the effect reruns and drops it).
   */
  function previewLater(patterns: string[], apply: (preview: AxoModelRulePreview) => void) {
    const scope = provider
    const corpusProviders = [...providers]
    let live = true
    const timer = setTimeout(() => {
      backend.axo.previewModelPolicy(scope, corpusProviders, patterns, host).then(
        (preview) => {
          if (live) apply(preview)
        },
        () => {
          // An unavailable preview shows no counts; saving still validates.
        }
      )
    }, PREVIEW_DELAY_MS)
    return () => {
      live = false
      clearTimeout(timer)
    }
  }

  $effect(() => {
    const patterns = [...new Set(entries)]
    void corpus
    saved = null
    if (patterns.length === 0) return
    return previewLater(patterns, ({ errors, matches, union }) => {
      saved = {
        byPattern: new Map(
          patterns.map((pattern, index) => [pattern, { error: errors[index], matches: matches[index] }])
        ),
        union
      }
    })
  })

  $effect(() => {
    const pattern = text
    void corpus
    draftPreview = null
    if (!pattern) return
    return previewLater([pattern], ({ errors, matches }) => {
      draftPreview = { text: pattern, error: errors[0], matches: matches[0] }
    })
  })

  const draftError = $derived(draftPreview?.text === text ? draftPreview.error : null)
  const canAdd = $derived(!disabled && !pending && text !== '' && !duplicate && draftError === null)

  async function submit(op: AxoModelRuleOp, pattern: string) {
    if (disabled || pending) return
    pending = true
    failure = null
    try {
      failure = await onEdit(op, pattern)
      // Clear only the text that was saved; typing since then stays.
      if (failure === null && op === 'add' && draft.trim() === pattern) draft = ''
    } finally {
      pending = false
    }
  }

  function plural(count: number): string {
    return `${count} ${count === 1 ? 'model' : 'models'}`
  }

  const uid = $props.id()
  const noteId = `${uid}-note`
</script>

<div class="flex flex-col gap-2">
  <div class="flex flex-col gap-0.5">
    <div class="flex items-baseline justify-between gap-2">
      <span class="text-sm font-medium text-bright">{label}</span>
      {#if entries.length > 0}
        <span class="text-xs text-muted">
          {entries.length}
          {entries.length === 1 ? 'rule' : 'rules'}{#if saved}
            · {total === null ? plural(saved.union) : `${saved.union} of ${plural(total)}`} match{/if}
        </span>
      {/if}
    </div>
    <p class="text-xs text-muted">{description}</p>
  </div>

  <div class="flex items-center gap-2">
    <Input
      class="flex-1 font-mono text-xs"
      bind:value={draft}
      oninput={() => (failure = null)}
      {placeholder}
      aria-label={`New ${side} rule`}
      aria-invalid={draftError !== null || failure !== null}
      aria-describedby={text || failure ? noteId : undefined}
      {disabled}
      onkeydown={(event) => {
        if (event.key !== 'Enter' || event.isComposing) return
        event.preventDefault()
        if (canAdd) void submit('add', text)
      }}
    />
    <Button size="sm" type="button" disabled={!canAdd} onclick={() => void submit('add', text)}>Add</Button>
  </div>

  <div id={noteId} aria-live="polite" class="contents">
    {#if failure}
      <p class="text-xs text-danger">{failure}</p>
    {:else if text}
      {#if draftError}
        <p class="text-xs text-danger">{draftError}</p>
      {:else if duplicate}
        <p class="text-xs text-subtle">Already in {side} rules.</p>
      {:else if draftPreview?.text === text && draftPreview.matches !== null}
        <p class="text-xs text-muted">
          Matches {total === null ? plural(draftPreview.matches) : `${draftPreview.matches} of ${plural(total)}`}.
        </p>
      {/if}
    {/if}
  </div>

  {#if rows.length > 0}
    <ul class="flex flex-col divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-surface">
      {#each rows as row (row.key)}
        {@const preview = saved?.byPattern.get(row.pattern)}
        <li class="flex h-9 items-center gap-2.5 px-3">
          <span class="min-w-0 flex-1 truncate font-mono text-xs text-fg" title={row.pattern}>{row.pattern}</span>
          {#if preview?.error}
            <span class="shrink-0 text-xs text-danger" title={preview.error}>Invalid regex</span>
          {:else if preview?.matches != null}
            <span class="shrink-0 font-mono text-xs text-subtle">{plural(preview.matches)}</span>
          {/if}
          <IconButton
            size="sm"
            tooltip={row.copies > 1 ? `Remove all ${row.copies} copies of ${row.pattern}` : `Remove ${row.pattern}`}
            disabled={disabled || pending}
            onclick={() => void submit('remove', row.pattern)}
          >
            <Icon icon={Cancel01Icon} size={12} />
          </IconButton>
        </li>
      {/each}
    </ul>
  {/if}
</div>
