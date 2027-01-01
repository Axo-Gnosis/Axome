<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { platform } from '$lib/platform'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import { Checkbox } from '$lib/components/ui/checkbox'
  import { Input } from '$lib/components/ui/input'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { openSharePairLink } from '$lib/features/sharing/actions'
  import { getMachines, machineName } from './state.svelte'
  import { machineNameError, pairCommand, pairForm, pairingFailure, parsePairLink } from './pairing.svelte'

  let {
    network,
    turnOn,
    joinBlocked
  }: {
    network?: boolean
    turnOn?: () => Promise<boolean>
    joinBlocked?: string
  } = $props()

  const machines = $derived(getMachines())
  let busy = $state(false)
  let openThis = $state(false)
  let error = $state('')
  let field = $state<HTMLInputElement | null>(null)

  const input = $derived(pairForm.input.trim())
  const link = $derived(parsePairLink(input))
  const typingLink = $derived(input.startsWith('axome-pair:'))

  // Never suggest replacing an unrelated machine with the same name.
  const suggestedName = $derived.by(() => {
    if (!link) return ''
    const match = machines.find((machine) => machine.id === link.id)
    if (match?.source === 'direct') return match.name
    const base = match?.name ?? link.name
    const taken = new Set(machines.filter(({ id }) => id !== link.id).map(({ name }) => name))
    let candidate = base
    for (let suffix = 2; taken.has(candidate); suffix++) candidate = `${base}-${suffix}`
    return candidate
  })

  const name = $derived(pairForm.name ?? suggestedName)
  const nameError = $derived(link && machineNameError(machines, link.id, name, 'pair'))
  const existing = $derived(machines.find((machine) => machine.source === 'direct' && machine.name === name))
  const blocked = $derived(link?.join && joinBlocked)
  const repairTarget = $derived(pairForm.name !== null && existing ? machineName(existing.id) : null)

  const command = $derived.by(() => {
    if (!input) return existing?.addresses[0] ? pairCommand(existing.addresses[0]) : null
    return typingLink || input.includes('://') ? null : pairCommand(input)
  })

  /** Bring the input into view and focus it, e.g. to start a re-pair. */
  export function focus(): void {
    field?.scrollIntoView({ block: 'nearest' })
    field?.focus()
  }

  function reset(): void {
    pairForm.input = ''
    pairForm.name = null
    openThis = false
    error = ''
  }

  async function copy(value: string): Promise<void> {
    try {
      await platform.clipboard.writeText(value)
    } catch {
      error = 'Could not copy to the clipboard.'
    }
  }

  async function pair(): Promise<void> {
    if (busy || !link || link.share || nameError || blocked) return
    busy = true
    error = ''
    const { join } = link
    const submitted = input
    const submittedName = name
    const replacing = !!existing
    try {
      // The link is single-use: never spend it unless the promised incoming access is really on.
      if (join && openThis && network === false && !(await turnOn?.())) {
        error =
          'Could not turn on incoming access, so the list was not joined. Check the service settings and try again.'
        return
      }
      const machine = await backend.machines.pair(submitted, submittedName, replacing)
      notify.success(
        join ? `Joined ${machine.name}'s machines` : replacing ? `Re-paired ${machine.name}` : `Paired ${machine.name}`
      )
      if (submitted === input) reset()
    } catch (cause) {
      error = pairingFailure(cause)
    } finally {
      busy = false
    }
  }
</script>

<div class="flex items-center justify-between gap-2">
  <p class="text-sm text-muted">Enter a hostname to get the pairing command, then paste the link here.</p>
  {#if pairForm.input || pairForm.name !== null}
    <Button size="xs" variant="ghost" disabled={busy} onclick={reset}>Clear</Button>
  {/if}
</div>

{#if repairTarget}
  <p class="text-md font-semibold text-bright">Re-pair {repairTarget}</p>
{/if}

<form
  class="flex flex-col gap-3"
  onsubmit={(event) => {
    event.preventDefault()
    void pair()
  }}
>
  <!-- Masked once it is a link: the token in it is a secret. -->
  <Input
    bind:ref={field}
    type={typingLink ? 'password' : 'text'}
    bind:value={pairForm.input}
    placeholder="homelab.local  or  axome-pair://…"
    aria-label="Machine hostname or pairing link"
    autocomplete="off"
    spellcheck={false}
    disabled={busy}
    class="font-mono text-sm"
    oninput={() => {
      error = ''
      openThis = false
    }}
  />

  {#if command}
    <div class="flex items-center gap-2 rounded-lg border border-edge bg-surface py-1.5 pr-1.5 pl-3">
      <code class="min-w-0 flex-1 truncate font-mono text-xs text-fg" title={command}>{command}</code>
      <Button size="xs" type="button" onclick={() => void copy(command)}>Copy</Button>
    </div>
    <p class="text-xs text-subtle">
      Run it, then paste the axome-pair:// link it prints. Links expire after 10 minutes.
    </p>
  {:else if typingLink && !link}
    <p class="text-sm text-danger" role="alert">Incomplete link. Copy the whole line starting with axome-pair://.</p>
  {/if}

  {#if link?.share}
    <Alert.Root variant="warning">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="m-0 text-sm">This is a share-host link — pair it in <strong>Settings → Sharing</strong>.</p>
        <Button
          type="button"
          size="xs"
          variant="outline"
          onclick={() => {
            openSharePairLink(input)
            reset()
          }}
        >
          Open Sharing
        </Button>
      </div>
    </Alert.Root>
  {:else if link}
    <div class="flex flex-col gap-3 rounded-lg border border-edge bg-surface p-3">
      <dl class="grid grid-cols-[6rem_1fr] gap-x-3 gap-y-1 text-sm">
        <dt class="text-muted">Machine ID</dt>
        <dd class="font-mono text-fg" title={link.id}>{link.id.slice(0, 8)}…{link.id.slice(-8)}</dd>
        <dt class="text-muted">Address</dt>
        <dd class="font-mono break-all text-fg">{link.addresses[0] ?? 'Through a relay'}</dd>
      </dl>
      <label class="flex items-center gap-3">
        <span class="w-24 shrink-0 text-sm text-muted">Name</span>
        <Input
          bind:value={() => name, (value) => (pairForm.name = value)}
          aria-invalid={!!nameError || undefined}
          disabled={busy}
          class="text-sm"
        />
      </label>
      {#if nameError}
        <p class="text-sm text-danger" role="alert">{nameError}</p>
      {:else if existing && existing.id !== link.id}
        <Alert.Root variant="warning">A different machine is saved as “{name}”. Re-pairing replaces it.</Alert.Root>
      {:else if existing}
        <p class="text-xs text-subtle">Replaces the saved pairing for {name}.</p>
      {/if}
      {#if blocked}
        <p class="text-sm text-danger" role="alert">{blocked}</p>
      {:else if link.join}
        <p class="text-sm text-fg">
          Join {name}'s machines. You'll be able to open {name} and the machines on its list. {name} decides which machines
          can open this one.
        </p>
        {#if link.relays.length}
          <p class="text-sm text-fg">
            Adds {link.relays.length}
            {link.relays.length === 1 ? 'relay' : 'relays'} from this list:
            <span class="font-mono break-all">{link.relays.map(({ url }) => url).join(', ')}</span>
          </p>
        {/if}
        {#if network === false && turnOn}
          <label class="flex items-center gap-2 text-sm text-fg">
            <Checkbox bind:checked={openThis} disabled={busy} />
            Let my other machines open this computer
          </label>
        {/if}
      {:else}
        <p class="text-sm text-fg">Pair with {name}. You'll be able to open {name}.</p>
      {/if}
      <div class="flex justify-end">
        <Button type="submit" size="sm" variant="accent" disabled={busy || !!nameError || !!blocked}>
          {busy ? 'Pairing…' : link.join ? 'Join list' : existing ? `Re-pair ${name}` : `Pair ${name}`}
        </Button>
      </div>
    </div>
  {/if}

  {#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
</form>
