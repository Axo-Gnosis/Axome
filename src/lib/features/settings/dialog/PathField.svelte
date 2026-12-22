<!--
  @component
  PathField — a folder path you can type or pick. Browse opens the system dialog for
  this computer, and Axome's folder picker on the machine the setting belongs to otherwise.

  @param value - the path as typed
  @param host - remote folder whose machine owns the setting; null for the local service
  @param onchange - the path changed, typed or picked
-->

<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { pickFolder } from '$lib/features/browser/pickFolder'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'

  let {
    value,
    host,
    placeholder,
    disabled = false,
    'aria-label': ariaLabel,
    onchange
  }: {
    value: string
    host: string | null
    placeholder?: string
    disabled?: boolean
    'aria-label'?: string
    onchange: (value: string) => void
  } = $props()

  let browsing = $state(false)

  async function browse() {
    browsing = true
    try {
      const path = await pickFolder(host)
      if (path) onchange(path)
    } catch (error) {
      notify.error('Choose folder failed', getErrorMessage(error))
    } finally {
      browsing = false
    }
  }
</script>

<div data-slot="path-field" class="flex items-center gap-2">
  <Input
    class="min-w-0 flex-1"
    {value}
    {placeholder}
    {disabled}
    aria-label={ariaLabel}
    oninput={(event) => onchange(event.currentTarget.value)}
  />
  <Button size="sm" disabled={disabled || browsing} onclick={browse}>Browse…</Button>
</div>
