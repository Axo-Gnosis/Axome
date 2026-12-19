<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { platform } from '$lib/platform'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { getMachines } from './state.svelte'
  import { fingerprintKey, pairCommand, pairForm, parsePairLink } from './pairing.svelte'

  let {
    network,
    turnOn,
    joinBlocked
  }: {
    network?: boolean
    turnOn?: () => void
    joinBlocked?: string
  } = $props()

  const machines = $derived(getMachines())
  let busy = $state(false)
  let error = $state('')

  const input = $derived(pairForm.input.trim())
  const link = $derived(parsePairLink(input))
  const typingLink = $derived(input.startsWith('axome-pair:'))
  const linkAddress = $derived(link ? `${link.host.includes(':') ? `[${link.host}]` : link.host}:${link.port}` : null)

  const match = $derived(
    link &&
      (machines.find((machine) => machine.id === fingerprintKey(link.fingerprint)) ??
        machines.find((machine) => machine.address === linkAddress))
  )

  // Never suggest replacing an unrelated machine with the same name.
  const suggestedName = $derived.by(() => {
    if (match) return match.name
    const base = link?.name ?? ''
    let candidate = base
    let suffix = 2
    while (machines.some((machine) => machine.name === candidate)) candidate = base + '-' + suffix++
    return candidate
  })

  const name = $derived(pairForm.name ?? suggestedName)
  const validName = $derived(/^[A-Za-z0-9_-]+$/.test(name))
  const existing = $derived(machines.find((machine) => machine.source === 'direct' && machine.name === name))
  const blocked = $derived(link?.join && joinBlocked)
  const repairTarget = $derived(pairForm.name !== null && existing ? pairForm.name : null)
  const identityChanged = $derived(!!existing && !!link && existing.id !== fingerprintKey(link.fingerprint))
  const addressChanged = $derived(!!existing && !!linkAddress && existing.address !== linkAddress)

  const command = $derived.by(() => {
    if (!input) return existing ? pairCommand(existing.address) : null
    return typingLink || input.includes('://') ? null : pairCommand(input)
  })

  function reset(): void {
    pairForm.input = ''
    pairForm.name = null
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
    if (busy || !link || !validName || blocked) return
    busy = true
    error = ''
    const { join } = link
    const submitted = input
    const replacing = !!existing
    try {
      const machine = await backend.machines.pair(submitted, name, replacing)
      notify.success(
        join ? `Joined ${machine.name}'s machines` : replacing ? `Re-paired ${machine.name}` : `Paired ${machine.name}`
      )
      if (submitted === input) reset()
    } catch {
      // Never surface backend text here: authentication errors may contain the submitted secret.
      error =
        'Pairing failed. The link may have expired or the machine is unreachable. Request a fresh link and try again.'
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
    id="remote-pair-input"
    type={typingLink ? 'password' : 'text'}
    bind:value={pairForm.input}
    placeholder="homelab.local  or  axome-pair://…"
    aria-label="Machine hostname or pairing link"
    autocomplete="off"
    spellcheck={false}
    disabled={busy}
    class="font-mono text-sm"
    oninput={() => (error = '')}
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

  {#if link}
    <div class="flex flex-col gap-3 rounded-lg border border-edge bg-surface p-3">
      <dl class="grid grid-cols-[6rem_1fr] gap-x-3 gap-y-1 text-sm">
        <dt class="text-muted">Host</dt>
        <dd class="font-mono break-all text-fg">{linkAddress}</dd>
      </dl>
      <label class="flex items-center gap-3">
        <span class="w-24 shrink-0 text-sm text-muted">Name</span>
        <Input
          bind:value={() => name, (value) => (pairForm.name = value)}
          aria-invalid={!validName || undefined}
          disabled={busy}
          class="text-sm"
        />
      </label>
      {#if !validName}
        <p class="text-sm text-danger" role="alert">Use only letters, numbers, underscores and hyphens.</p>
      {:else if existing}
        <p class="text-xs text-subtle">Replaces the saved pairing for {name}.</p>
      {/if}
      {#if identityChanged}
        <Alert.Root variant="warning">
          This fingerprint differs from the one saved for {name}. Continue only if the machine was reinstalled or its
          identity was reset.
        </Alert.Root>
      {/if}
      {#if addressChanged}
        <p class="text-xs text-subtle">
          Address changes from <span class="font-mono">{existing?.address}</span> to
          <span class="font-mono">{linkAddress}</span>.
        </p>
      {/if}
      {#if blocked}
        <p class="text-sm text-danger" role="alert">{blocked}</p>
      {:else if link.join}
        <p class="text-sm text-fg">
          Join {name}'s machines. You'll be able to open {name} and the machines on its list. {name} decides which machines
          can open this one.
        </p>
        {#if network === false}
          <div class="flex items-center gap-2 text-sm text-muted">
            Others can't open this machine.
            <Button type="button" size="xs" disabled={busy || !turnOn} onclick={turnOn}>Turn on?</Button>
          </div>
        {/if}
      {:else}
        <p class="text-sm text-fg">Pair with {name}. You'll be able to open {name}.</p>
      {/if}
      <div class="flex justify-end">
        <Button type="submit" size="sm" variant="accent" disabled={busy || !validName || !!blocked}>
          {busy ? 'Pairing…' : link.join ? 'Join list' : existing ? `Re-pair ${name}` : `Pair ${name}`}
        </Button>
      </div>
    </div>
  {/if}

  {#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
</form>
