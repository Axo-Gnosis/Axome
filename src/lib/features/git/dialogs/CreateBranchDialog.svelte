<!--
  @component
  CreateBranchDialog: name + base ref + auto-checkout toggle.

  Validates the branch name client-side against a subset of
  `git check-ref-format` rules so obvious mistakes get inline error
  text. Server-side validation in `validated_ref_name` is the final
  authority, so any name git itself accepts but our regex misses
  still surfaces in the response.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { Checkbox } from '$lib/components/ui/checkbox'
  import * as Dialog from '$lib/components/ui/dialog'
  import { Input } from '$lib/components/ui/input'
  import { Select } from '$lib/components/ui/select'
  import * as branches from '$lib/features/git/branches.svelte'
  import { runGitAction } from '$lib/features/git/state.svelte'
  import { validateBranchName } from '$lib/utils/git/branchValidation'
  import BranchListStatus from '$lib/features/git/dialogs/BranchListStatus.svelte'
  import DialogError from '$lib/features/git/dialogs/DialogError.svelte'
  import { runDialogSubmit } from '$lib/features/git/dialogs/runDialogSubmit.svelte'

  let {
    open = $bindable(false),
    folderPath,
    defaultBase
  }: {
    open?: boolean
    folderPath: string
    /** An explicit ref (tag, hash, branch), or null for the current branch as the fresh list reports it. */
    defaultBase: string | null
  } = $props()

  let name = $state('')
  let picked = $state<string | null>(null)
  let alsoCheckout = $state(true)

  const submitState = runDialogSubmit({
    run: async () => {
      await runGitAction(folderPath, (path) =>
        backend.git.branch(path, { kind: 'create', name, base, checkout: alsoCheckout })
      )
      if (alsoCheckout) branches.markRecent(folderPath, name)
    },
    onDone: () => (open = false)
  })

  // A restored preview list may name branches that no longer exist, so the picker waits for the fresh one.
  let loading = $derived(!branches.hasBranchList(folderPath))
  let list = $derived(loading ? [] : (branches.byFolder.get(folderPath)?.list ?? []))
  let requestedBase = $derived(defaultBase ?? (loading ? '' : (list.find((b) => b.isCurrent)?.name ?? 'HEAD')))
  let baseOptions = $derived.by(() => {
    const names = list.map((branch) => branch.name)
    return [...new Set(!requestedBase || names.includes(requestedBase) ? names : [requestedBase, ...names])]
  })
  // A pick the fresh list no longer offers falls back to the requested base.
  let base = $derived(picked !== null && baseOptions.includes(picked) ? picked : requestedBase)

  let nameError = $derived(name.length === 0 ? null : validateBranchName(name))
  let canSubmit = $derived(name.length > 0 && !nameError && base.length > 0 && !loading && !submitState.busy)
</script>

<Dialog.Root bind:open>
  {#if open}
    <Dialog.Content>
      <Dialog.Header>
        <Dialog.Title>Create Branch</Dialog.Title>
        <Dialog.Description>Branch off an existing ref.</Dialog.Description>
      </Dialog.Header>

      <div class="mt-2 space-y-3">
        <label class="block space-y-1">
          <span class="text-xs font-medium text-muted">Name</span>
          <Input bind:value={name} placeholder="feature/my-branch" class="text-sm" spellcheck={false} autofocus />
          <DialogError message={nameError} />
        </label>

        <label class="block space-y-1">
          <span class="text-xs font-medium text-muted">Based on</span>
          <Select
            value={base}
            onValueChange={(next) => (picked = next)}
            items={baseOptions}
            disabled={loading}
            placeholder="Select a base"
          />
        </label>
        <BranchListStatus {folderPath} />

        <label class="flex items-center gap-2 text-sm text-fg">
          <Checkbox bind:checked={alsoCheckout} />
          <span>Switch to it after creating</span>
        </label>

        <DialogError message={submitState.error} />
      </div>

      <Dialog.Footer>
        <Button variant="ghost" disabled={submitState.busy} onclick={() => (open = false)}>Cancel</Button>
        <Button variant="accent" disabled={!canSubmit} onclick={submitState.submit}>
          {submitState.busy ? 'Creating…' : 'Create'}
        </Button>
      </Dialog.Footer>
    </Dialog.Content>
  {/if}
</Dialog.Root>
