<!--
  @component
  PiSignInDialog — a searchable palette of every provider and method pi can sign
  in to. Choosing a row hands the sign-in to `ProviderLoginDialog` through
  `onChoose`. Reached from Accounts.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import * as Command from '$lib/components/ui/command'
  import { PaletteDialog, PaletteFooter } from '$lib/components/ui/command'
  import { Spinner } from '$lib/components/ui/progress'
  import type { LoginRequest } from '$lib/features/accounts/providers'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoPiCredentials, AxoPiMethod, AxoPiSignInOption } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { splitTokens } from '$lib/utils/queryTokens'
  import { CheckIcon } from '@hugeicons/core-free-icons'

  let {
    open,
    host,
    credentials,
    signedIn = new Set<string>(),
    onClose,
    onChoose
  }: {
    open: boolean
    host: string | null
    /** The credential mode the options were asked for; a change reloads them. */
    credentials: AxoPiCredentials
    /** pi provider ids (no `pi-` prefix) that already have an account. */
    signedIn?: ReadonlySet<string>
    onClose: () => void
    onChoose: (request: LoginRequest) => void
  } = $props()

  /** One row per provider and method, so every way in is one keystroke away. */
  interface Row {
    key: string
    provider: string
    name: string
    method: AxoPiMethod
    label: string
  }

  let options = $state<AxoPiSignInOption[] | null>(null)
  let error = $state<string | null>(null)
  let search = $state('')

  const rows = $derived<Row[]>(
    (options ?? []).flatMap((option) =>
      option.methods.map((method) => ({
        key: `${option.provider}:${method.method}`,
        provider: option.provider,
        name: option.name,
        method: method.method,
        label: method.label
      }))
    )
  )

  $effect(() => {
    if (!open) return
    const owner = host
    void credentials
    let live = true
    options = null
    error = null
    search = ''
    backend.axo.piSignInOptions(owner).then(
      (result) => {
        if (!live) return
        options = [...result].sort((a, b) => a.name.localeCompare(b.name) || a.provider.localeCompare(b.provider))
      },
      (cause) => {
        if (live) error = getErrorMessage(cause)
      }
    )
    // Late replies after close or a host or mode change are ignored.
    return () => {
      live = false
    }
  })

  // Every typed word must appear in the row's name, pi id or method; rows keep their order.
  function filter(value: string, search: string, keywords: string[] = []): number {
    const haystack = [value, ...keywords].join(' ').toLowerCase()
    return splitTokens(search.toLowerCase()).every((word) => haystack.includes(word)) ? 1 : 0
  }

  function choose(row: Row) {
    const { provider, name, method } = row
    onClose()
    onChoose({
      title: `Sign In to ${name} via pi`,
      detail: null,
      start: (target) => backend.axo.piSignInStart(provider, method, target)
    })
  }
</script>

<PaletteDialog
  {open}
  onOpenChange={(next) => {
    if (!next) onClose()
  }}
  label="Add pi Account"
>
  <Command.Root label="pi providers" {filter} loop class="min-h-0 overflow-visible rounded-none">
    <Command.Input aria-label="Search pi providers" placeholder="Search pi providers…" bind:value={search} />
    <Command.List class="max-h-[50vh]">
      {#if error !== null}
        <p role="alert" class="px-3 py-6 text-center text-sm text-danger">{error}</p>
      {:else if options === null}
        <div class="flex justify-center py-6"><Spinner label="Loading pi providers" /></div>
      {:else if rows.length === 0}
        <p class="py-6 text-center text-sm text-muted">pi has no providers to sign in to.</p>
      {:else}
        <Command.Empty>No pi provider matches.</Command.Empty>
        <Command.Group heading="Sign in with pi">
          {#each rows as row (row.key)}
            {@const has = signedIn.has(row.provider)}
            <Command.Item value={row.key} keywords={[row.name, row.provider, row.label]} onSelect={() => choose(row)}>
              <span class="min-w-0 truncate text-fg">{row.name}</span>
              <span class="shrink-0 font-mono text-xs text-subtle">{row.provider}</span>
              <span class="ml-auto flex shrink-0 items-center gap-2 text-xs text-muted">
                {#if has}
                  <span class="flex items-center gap-1 text-accent">
                    <Icon icon={CheckIcon} size={12} class="text-accent" />Signed in
                  </span>
                {/if}
                {row.label}
              </span>
            </Command.Item>
          {/each}
        </Command.Group>
      {/if}
    </Command.List>
  </Command.Root>
  <PaletteFooter hints={[{ keys: ['↵'], label: 'sign in' }]} />
</PaletteDialog>
