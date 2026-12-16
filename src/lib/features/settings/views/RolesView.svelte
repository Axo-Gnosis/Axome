<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { Chip } from '$lib/components/ui/chip'
  import { Select } from '$lib/components/ui/select'
  import { SelectorPicker, ROLE_NAME } from '$lib/features/chat/elements/model-picker'
  import { resolveSelector, splitSelector } from '$lib/features/chat/elements/model-picker/selector'
  import { BUILTIN_ROLES, axoModels, settingsRoles } from '$lib/features/settings/state/axo.svelte'
  import type { AxoProviderModel } from '$lib/types/backend'
  import { formatList } from '$lib/features/chat/format'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import { createAxoFields } from './axoFields.svelte'

  const fields = createAxoFields()
  const fixed: readonly string[] = BUILTIN_ROLES
  // What each built-in role is used for (design.md D11).
  const roleDescriptions: Record<string, string> = {
    default: 'Primary model; fallback for every role',
    reason: 'Planning, research and reasoning',
    work: 'Delegated task subagents',
    dash: 'Fast exploration',
    conduct: 'Orchestrating subagents',
    memory: 'Background memory capture. Runs after sessions; a local model keeps it free.'
  }
  let settings = $derived(fields.settings)
  // Settings are host-scoped and must load models even with no folder open.
  const available = axoModels(fields.host)
  let models = $derived(available.models)
  let custom = $state<string[]>([])
  let newName = $state('')

  // `@default` is `defaultModel`; every other role lives in `modelRoles`.
  function pathOf(name: string): string[] {
    return name === 'default' ? ['defaultModel'] : ['modelRoles', name]
  }

  // Each role once: its draft over the saved value, and the live model it resolves to.
  const rows = $derived(
    settingsRoles(settings?.modelRoles, settings?.defaultModel, custom).map((role) => {
      const selected = String(fields.value(pathOf(role.name), role.model))
      return { name: role.name, selected, live: selected ? resolveSelector(selected, models)?.model : undefined }
    })
  )
  let validName = $derived(ROLE_NAME.test(newName) && !rows.some((row) => row.name === newName))
  // Placeholder of an unset role: what it falls back to.
  const inherits = $derived.by(() => {
    const fallback = rows.find((row) => row.name === 'default')
    if (!fallback?.selected) return 'Uses @default'
    return `${fallback.live?.name ?? fallback.selected} from @default`
  })

  // Blocked models leave `models`, so a provider-qualified selection that no live model resolves is
  // looked up through its provider: the raw text before the first slash, suffixes left unparsed.
  const missing = $derived(
    available.loading
      ? ''
      : [
          ...new Set(
            rows.flatMap(({ selected, live }) => {
              const slash = selected.indexOf('/')
              return live || slash < 1 || selected.startsWith('@') ? [] : [selected.slice(0, slash)]
            })
          )
        ]
          .sort()
          .join('\n')
  )
  let blockedModels = $state<AxoProviderModel[]>([])
  $effect(() => {
    // Recheck whenever the live list reloads too: a provider already listed may block another model.
    void available.models
    if (!missing) {
      blockedModels = []
      return
    }
    let stale = false
    backend.axo.providerModels(missing.split('\n'), fields.host).then(
      (listed) => {
        if (!stale) blockedModels = Object.values(listed).flatMap((list) => list.filter((m) => m.blockedBy.length))
      },
      // The warning is advisory; the backend still refuses blocked models on save.
      () => {
        if (!stale) blockedModels = []
      }
    )
    return () => {
      stale = true
    }
  })

  // The blocked model an unresolved selection points at, matching its selector with or without suffixes.
  function blockedFor({ selected, live }: (typeof rows)[number]): AxoProviderModel | undefined {
    if (!selected || live) return undefined
    const selector = splitSelector(selected, blockedModels)?.model
    return blockedModels.find((row) => row.selector === selector)
  }

  function update(name: string, selector: string) {
    fields.save(pathOf(name), selector || null, selector)
  }

  function add() {
    if (!validName) return
    custom = [...custom, newName]
    newName = ''
  }

  function remove(name: string) {
    custom = custom.filter((entry) => entry !== name)
    update(name, '')
  }
</script>

<SettingsSection title="Model Switching">
  <SettingRow
    label="Tier after switching model"
    description="Whether Flex, Fast or Ultrafast survives a model change in a chat."
  >
    <Select
      aria-label="Tier after switching model"
      value={settings?.serviceTier.onModelChange ?? 'reset'}
      disabled={!settings}
      items={[
        { value: 'reset', label: 'Reset to Standard' },
        { value: 'keep', label: 'Keep selected tier' }
      ]}
      onValueChange={(next) => fields.save(['serviceTier', 'onModelChange'], next)}
    />
  </SettingRow>
</SettingsSection>

<SettingsSection
  title="Roles"
  description="Unset roles use @default. With no @default, the first model you pick in a chat becomes it."
>
  {#if available.loading}<p class="text-sm text-muted">Loading models…</p>{/if}
  {#if available.error}<p class="text-sm text-danger" role="alert">{available.error}</p>{/if}
  <div class="flex flex-col gap-2">
    {#each rows as row (row.name)}
      {@const { name, selected } = row}
      {@const blocked = blockedFor(row)}
      <div
        class="grid grid-cols-[minmax(9rem,1fr)_minmax(0,2.4fr)_4.5rem] items-center gap-3 rounded-lg border bg-surface px-3 py-2.5
               {selected ? 'border-accent/40' : 'border-edge'}"
      >
        <div class="flex min-w-0 flex-col gap-1">
          <span class="flex items-center gap-1.5">
            <Chip tone={selected ? 'accent' : 'default'} class="font-mono">@{name}</Chip>
            {#if blocked}<Badge variant="warning" title={`Blocked by ${formatList(blocked.blockedBy)}`}>Blocked</Badge
              >{/if}
          </span>
          {#if blocked}
            <span class="text-sm text-warning"
              >{blocked.name} is blocked by {formatList(blocked.blockedBy)}. Pick another model.</span
            >
          {:else}
            <span class="text-sm text-muted">{roleDescriptions[name] ?? 'Custom role'}</span>
          {/if}
        </div>

        <!-- No `roles` prop: pickers offer concrete models only. -->
        <SelectorPicker
          value={selected}
          {models}
          none={name === 'default' ? 'Not set' : inherits}
          modelLabel={`Model for @${name}`}
          disabled={!settings || available.loading}
          onSelect={(joined) => update(name, joined)}
        />
        <div class="flex justify-end">
          {#if !fixed.includes(name)}
            <Button size="sm" variant="ghost" disabled={!settings} onclick={() => remove(name)}>Remove</Button>
          {:else if selected}
            <Button size="sm" variant="ghost" disabled={!settings} onclick={() => update(name, '')}>Clear</Button>
          {:else}
            <span class="px-2.5 text-subtle" aria-label="Nothing to reset">—</span>
          {/if}
        </div>
      </div>
    {/each}
  </div>
  <SettingRow
    label="Custom role"
    description={newName && !validName
      ? 'Use a unique name starting with a lowercase letter, followed by lowercase letters, digits or hyphens.'
      : undefined}
    stacked
    as="div"
  >
    <div class="flex items-center gap-2">
      <Input aria-label="Custom role name" placeholder="custom-role" bind:value={newName} />
      <Button size="sm" disabled={!settings || !validName} onclick={add}>Add Role</Button>
    </div>
  </SettingRow>
</SettingsSection>
