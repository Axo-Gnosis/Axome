<script lang="ts">
  import { untrack } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import * as Dialog from '$lib/components/ui/dialog'
  import { Input } from '$lib/components/ui/input'
  import { Select } from '$lib/components/ui/select'
  import { selectFolder } from '$lib/features/browser/state.svelte'
  import { machineName } from '$lib/features/machines/state.svelte'
  import { createWorktree } from '$lib/features/git/actions.svelte'
  import * as branches from '$lib/features/git/branches.svelte'
  import BranchListStatus from '$lib/features/git/dialogs/BranchListStatus.svelte'
  import DialogError from '$lib/features/git/dialogs/DialogError.svelte'
  import { runDialogSubmit } from '$lib/features/git/dialogs/runDialogSubmit.svelte'
  import { FolderOpenIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import type { GitWorktreeCheckout } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { validateBranchName } from '$lib/utils/git/branchValidation'
  import { hostOf, locationKey, splitLocation } from '$lib/utils/location'

  let {
    open = $bindable(false),
    folderPath,
    initialCheckout
  }: {
    open?: boolean
    folderPath: string
    initialCheckout?: GitWorktreeCheckout
  } = $props()

  // The parent mounts a fresh draft on each opening. Folder/tab changes must
  // never redirect an already-open draft or an awaited folder selection.
  const initiatingRootPath = untrack(() => folderPath)
  const initial = untrack(() => initialCheckout ?? ({ kind: 'new_branch', name: '', base: 'HEAD' } as const))
  const host = $derived(machineName(hostOf(initiatingRootPath)))
  const rootPath = splitLocation(initiatingRootPath).path
  const refChoicesId = $props.id()

  let mode = $state<GitWorktreeCheckout['kind']>(initial.kind)
  let name = $state(initial.kind === 'new_branch' ? initial.name : '')
  let pickedExisting = $state(initial.kind === 'existing_branch' ? initial.name : '')
  let base = $state(initial.kind === 'new_branch' ? initial.base : 'HEAD')
  let revision = $state(initial.kind === 'detached' ? initial.rev : 'HEAD')
  let destination = $state('')
  let destinationEdited = $state(false)
  let selectedRoot = $state<string | null>(null)
  let suggestionBusy = $state(false)
  let suggestionError = $state<string | null>(null)
  let browseBusy = $state(false)
  let browseError = $state<string | null>(null)
  let suggestionRefresh = $state(0)
  let suggestionGeneration = 0

  // A restored preview list may name branches that no longer exist, so choices wait for the fresh one.
  let loading = $derived(!branches.hasBranchList(initiatingRootPath))
  let list = $derived(loading ? [] : (branches.byFolder.get(initiatingRootPath)?.list ?? []))
  let existingOptions = $derived(
    list
      .filter((branch) => branch.kind === 'local' && !branch.isCurrent && branch.worktreePath === null)
      .map((branch) => branch.name)
  )
  let existingBranch = $derived(existingOptions.includes(pickedExisting) ? pickedExisting : '')
  let refOptions = $derived([...new Set(['HEAD', ...list.map((branch) => branch.name)])])
  let checkout = $derived.by((): GitWorktreeCheckout => {
    if (mode === 'existing_branch') return { kind: 'existing_branch', name: existingBranch }
    if (mode === 'detached') return { kind: 'detached', rev: revision.trim() }
    return { kind: 'new_branch', name, base: base.trim() }
  })
  let nameError = $derived(mode === 'new_branch' && name.length > 0 ? validateBranchName(name) : null)
  let validCheckout = $derived(
    !loading &&
      (mode === 'existing_branch'
        ? existingBranch.length > 0
        : mode === 'detached'
          ? revision.trim().length > 0
          : name.length > 0 && !nameError && base.trim().length > 0)
  )

  const submitState = runDialogSubmit({
    run: async () => {
      const path = initiatingRootPath
      // The field shows the host-native path; the request needs the location key.
      const target = locationKey(hostOf(path), destination)
      const selection: GitWorktreeCheckout = { ...checkout }
      await createWorktree(path, target, selection, () => (open = false))
    },
    onDone: () => (open = false)
  })

  let blocked = $derived(submitState.busy || browseBusy)
  let canSubmit = $derived(
    validCheckout &&
      destination.trim().length > 0 &&
      !blocked &&
      !suggestionBusy &&
      (destinationEdited || !suggestionError)
  )

  $effect(() => {
    // Picking the same root again is still an explicit request for a fresh suggestion.
    void suggestionRefresh
    const selection = checkout
    const root = selectedRoot
    const generation = ++suggestionGeneration
    if (!open || destinationEdited || !validCheckout) {
      suggestionBusy = false
      suggestionError = null
      return
    }

    suggestionBusy = true
    suggestionError = null
    void backend.git
      .defaultWorktreePath(initiatingRootPath, selection, root)
      .then((path) => {
        if (generation === suggestionGeneration && open && !destinationEdited) destination = splitLocation(path).path
      })
      .catch((error: unknown) => {
        if (generation === suggestionGeneration && open && !destinationEdited) suggestionError = getErrorMessage(error)
      })
      .finally(() => {
        if (generation === suggestionGeneration) suggestionBusy = false
      })
    return () => {
      suggestionGeneration++
    }
  })

  async function browse() {
    if (blocked) return
    browseBusy = true
    browseError = null
    try {
      const root = await selectFolder({ path: initiatingRootPath })
      if (!open || root === null) return
      selectedRoot = root
      destinationEdited = false
      suggestionRefresh++
    } catch (error) {
      if (open) browseError = getErrorMessage(error)
    } finally {
      browseBusy = false
    }
  }

  function dismiss(nextOpen: boolean) {
    if (!blocked) open = nextOpen
  }
</script>

<Dialog.Root {open} onOpenChange={dismiss}>
  {#if open}
    <Dialog.Content
      escapeKeydownBehavior={blocked ? 'ignore' : 'close'}
      interactOutsideBehavior={blocked ? 'ignore' : 'close'}
      aria-busy={blocked}
    >
      <Dialog.Header>
        <Dialog.Title>Create Worktree</Dialog.Title>
        <Dialog.Description>Create an isolated checkout from this repository.</Dialog.Description>
      </Dialog.Header>

      <form
        onsubmit={(event) => {
          event.preventDefault()
          if (canSubmit) void submitState.submit()
        }}
      >
        <fieldset disabled={blocked} class="mt-2 space-y-3">
          <div class="space-y-1 text-xs text-muted">
            <div>Host: <span class="text-fg">{host}</span></div>
            <div class="truncate font-mono text-2xs text-subtle" title={rootPath}>{rootPath}</div>
          </div>

          <label class="block space-y-1">
            <span class="text-xs font-medium text-muted">Checkout</span>
            <Select
              bind:value={mode}
              disabled={blocked}
              items={[
                { value: 'new_branch', label: 'New Branch' },
                { value: 'existing_branch', label: 'Existing Branch' },
                { value: 'detached', label: 'Commit (Detached)' }
              ]}
            />
          </label>

          {#if mode === 'new_branch'}
            <label class="block space-y-1">
              <span class="text-xs font-medium text-muted">Branch Name</span>
              <Input
                bind:value={name}
                placeholder="feature/my-branch"
                class="font-mono text-sm"
                spellcheck={false}
                autofocus
              />
              <DialogError message={nameError} />
            </label>
            <label class="block space-y-1">
              <span class="text-xs font-medium text-muted">Based On</span>
              <Input
                bind:value={base}
                disabled={loading}
                list={refChoicesId}
                placeholder="HEAD"
                class="font-mono text-sm"
                spellcheck={false}
              />
            </label>
          {:else if mode === 'existing_branch'}
            <label class="block space-y-1">
              <span class="text-xs font-medium text-muted">Branch</span>
              <Select
                value={existingBranch}
                onValueChange={(next) => (pickedExisting = next)}
                disabled={blocked || loading}
                class="font-mono"
                placeholder="Select a local branch"
                items={existingOptions}
              />
            </label>
            {#if !loading}
              <p class="text-xs text-subtle">
                {existingOptions.length === 0
                  ? 'No unoccupied local branches available.'
                  : 'Branches already checked out in a worktree are excluded.'}
              </p>
            {/if}
          {:else}
            <label class="block space-y-1">
              <span class="text-xs font-medium text-muted">Commit or Ref</span>
              <Input
                bind:value={revision}
                disabled={loading}
                list={refChoicesId}
                placeholder="HEAD"
                class="font-mono text-sm"
                spellcheck={false}
              />
            </label>
            <p class="text-xs text-subtle">Creates a detached HEAD without a branch.</p>
          {/if}

          <BranchListStatus folderPath={initiatingRootPath} />

          <datalist id={refChoicesId}>
            {#each refOptions as ref (ref)}<option value={ref}></option>{/each}
          </datalist>

          <div class="space-y-1">
            <label for={`${refChoicesId}-destination`} class="text-xs font-medium text-muted">Destination</label>
            <div class="flex items-center gap-1.5">
              <Input
                id={`${refChoicesId}-destination`}
                bind:value={destination}
                oninput={() => (destinationEdited = true)}
                placeholder="Full destination path"
                class="min-w-0 flex-1 font-mono text-sm"
                spellcheck={false}
              />
              <Button type="button" size="sm" onclick={() => void browse()}>
                <Icon icon={FolderOpenIcon} size={14} />
                {browseBusy ? 'Browsing…' : 'Browse…'}
              </Button>
            </div>
            {#if suggestionBusy}<p class="text-2xs text-subtle" role="status">Suggesting destination…</p>{/if}
            <p class="text-2xs text-subtle">Destination and copied files stay on {host}.</p>
            <DialogError message={suggestionError} />
            <DialogError message={browseError} />
          </div>

          <p class="text-xs text-muted">
            Tasks marked <code class="font-mono">worktreeCreated</code> run after files are copied.
          </p>
          <DialogError message={submitState.error} />
        </fieldset>

        <Dialog.Footer>
          <Button type="button" variant="ghost" disabled={blocked} onclick={() => dismiss(false)}>Cancel</Button>
          <Button type="submit" variant="accent" disabled={!canSubmit}>
            {submitState.busy ? 'Creating…' : 'Create Worktree'}
          </Button>
        </Dialog.Footer>
      </form>
    </Dialog.Content>
  {/if}
</Dialog.Root>
