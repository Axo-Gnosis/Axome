<script lang="ts">
  import { untrack } from 'svelte'
  import { outcomeUnknown } from '$lib/api/client.protocol'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import * as Dialog from '$lib/components/ui/dialog'
  import LocationPicker from '$lib/features/inbox/LocationPicker.svelte'
  import { copyChat } from '$lib/features/workbench/actions.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { closeCopyChatDialog, type CopyMode } from './copy.svelte'

  let { source, mode }: { source: { folderPath: string; sessionId: string }; mode: CopyMode } = $props()
  let target = $state(untrack(() => source.folderPath))
  let copying = $state(false)
  let error = $state('')
  const disabled = $derived(copying || target === source.folderPath)

  async function submit() {
    if (disabled) return
    copying = true
    error = ''
    try {
      if (await copyChat(source, target, mode)) {
        closeCopyChatDialog()
        return
      }
    } catch (cause) {
      error = outcomeUnknown(cause)
        ? 'The copy may have succeeded. Check the destination before trying again.'
        : getErrorMessage(cause)
    }
    copying = false
  }
</script>

<Dialog.Root
  open
  onOpenChange={(open) => {
    if (!open && !copying) closeCopyChatDialog()
  }}
>
  <Dialog.Content
    aria-busy={copying}
    escapeKeydownBehavior={copying ? 'ignore' : 'close'}
    interactOutsideBehavior={copying ? 'ignore' : 'close'}
  >
    <Dialog.Header>
      <Dialog.Title>{mode === 'continue' ? 'Continue in…' : 'Fork to…'}</Dialog.Title>
      <Dialog.Description
        >Copies this chat, its subagents and its files to the new location. {mode === 'continue'
          ? 'The original is marked Done.'
          : 'The original stays as it is.'}</Dialog.Description
      >
    </Dialog.Header>
    <LocationPicker value={target} onChange={(location: string) => (target = location)} disabled={copying} />
    {#if error}
      <Alert.Root variant="danger" class="mt-3"><Alert.Description>{error}</Alert.Description></Alert.Root>
    {/if}
    <Dialog.Footer>
      <Button variant="ghost" disabled={copying} onclick={closeCopyChatDialog}>Cancel</Button>
      <Button variant="accent" {disabled} onclick={submit}>
        {copying ? 'Copying…' : mode === 'continue' ? 'Continue here' : 'Fork here'}
      </Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
