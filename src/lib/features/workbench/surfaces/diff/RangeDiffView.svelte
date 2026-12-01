<script lang="ts">
  import { backend } from '$lib/api/backend'
  import type { FileDiff } from '$lib/types/backend'
  import { getGitRevision, getGitSummary } from '$lib/features/git/state.svelte'
  import DiffStack from '$lib/features/workbench/surfaces/diff/DiffStack.svelte'
  import { gitDiffSource } from '$lib/features/workbench/surfaces/diff/diffSource'
  import { GitCompareIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { createTrackedAsyncLoad } from '$lib/utils/trackedAsyncLoad.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'

  let {
    folderPath,
    base,
    baseLabel,
    target,
    targetLabel,
    initialFile = null
  }: {
    folderPath: string
    base: string
    baseLabel: string
    target: string | null
    targetLabel: string
    initialFile?: string | null
  } = $props()

  // The working tree also changes when HEAD moves with no uncommitted changes (checkout, reset).
  let changeSignature = $derived.by(() => {
    if (target !== null) return ''
    const summary = getGitSummary(folderPath)
    const changes = (summary?.changes ?? []).map(
      (change) => `${change.path}:${change.status}:${change.additions}:${change.deletions}`
    )
    return [getGitRevision(folderPath), summary?.head ?? '', ...changes].join('\0')
  })
  let files = $state<FileDiff[]>([])
  let loaded = $state(false)
  let error = $state<string | null>(null)
  let loadedRange = ''
  const rangeLoad = createTrackedAsyncLoad<string>()
  let loading = $derived(rangeLoad.loading)

  $effect(() => {
    const path = folderPath
    const oldRev = base
    const newRev = target
    const range = `${path}|${oldRev}|${newRev ?? ''}`
    rangeLoad.run(`${range}|${changeSignature}`, async (isCurrent) => {
      error = null
      // A working-tree refresh of the same range keeps the list on screen until the new one arrives.
      if (range !== loadedRange) {
        loadedRange = range
        loaded = false
        files = []
      }
      try {
        const result = await backend.git.diffRange(path, oldRev, newRev)
        if (!isCurrent()) return
        files = result
        loaded = true
      } catch (cause) {
        if (isCurrent()) error = getErrorMessage(cause)
      }
    })
  })

  const source = $derived(gitDiffSource(folderPath, { kind: 'range', base, target }))
</script>

<div class="flex h-full flex-col overflow-hidden">
  <div class="shrink-0 border-b border-edge bg-surface px-4 py-3">
    <h2 class="mb-2 text-md leading-snug font-semibold text-bright">{baseLabel} ↔ {targetLabel}</h2>
    <div class="flex items-center gap-2 text-sm text-muted">
      <Icon icon={GitCompareIcon} size={12} />
      <span class="font-mono">{base.slice(0, 7)} ↔ {target?.slice(0, 7) ?? 'working tree'}</span>
    </div>
  </div>
  {#if error}
    <div class="px-4 py-3 text-base text-danger">{error}</div>
  {:else if loaded && files.length === 0}
    <div class="flex flex-1 items-center justify-center text-base text-subtle">
      No changes between {baseLabel} and {targetLabel}.
    </div>
  {:else}
    <DiffStack {files} {source} refreshKey={changeSignature} loading={loading && !loaded} {initialFile} {folderPath} />
  {/if}
</div>
