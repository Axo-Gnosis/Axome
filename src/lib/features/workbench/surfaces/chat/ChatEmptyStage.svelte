<script lang="ts">
  import * as Alert from '$lib/components/ui/alert'
  import { BlurFade } from '$lib/components/ui/blur-fade'
  import { Button } from '$lib/components/ui/button'
  import { DEFAULT_PERSONA_DESCRIPTION } from '$lib/features/chat/format'
  import LocationPicker from '$lib/features/locations/LocationPicker.svelte'
  import { openSettingsPage } from '$lib/features/settings/dialog/actions'
  import { openDraftAt } from '$lib/features/workbench/actions.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatAgentInfo } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { getPathColor } from '$lib/utils/pathColor'
  import { splitLocation } from '$lib/utils/location'
  import { folderName } from '$lib/utils/paths'
  import { ChevronRightIcon, UserIcon } from '@hugeicons/core-free-icons'

  let {
    folderPath,
    personas,
    selectedAgent,
    personaDisabled,
    onSelectPersona,
    catalogMessage,
    catalogError
  }: {
    folderPath: string
    personas: ChatAgentInfo[]
    selectedAgent: string | null
    personaDisabled: boolean
    onSelectPersona: (agent: string | null) => void
    catalogMessage: string | null
    catalogError: boolean
  } = $props()

  const displayPath = $derived(splitLocation(folderPath).path)

  const personaCards = $derived([
    { name: null, label: 'Default', description: DEFAULT_PERSONA_DESCRIPTION },
    ...personas.map((agent) => ({ name: agent.name, label: agent.name, description: agent.description }))
  ])
</script>

<div data-slot="chat-empty-stage" class="mx-auto flex w-full max-w-3xl flex-1 flex-col justify-center gap-6 py-8">
  <BlurFade delay={0.04} duration={0.45} offset={8}>
    <header class="flex flex-col gap-3">
      <div class="flex min-w-0 items-baseline gap-2.5">
        <span class="flex min-w-0 items-center gap-2">
          <Icon
            icon={ChevronRightIcon}
            size={20}
            class="shrink-0"
            style="color: {getPathColor(folderPath)}"
            aria-hidden="true"
          />
          <h1 class="truncate text-3xl font-bold text-bright">{folderName(folderPath)}</h1>
        </span>
        <span class="min-w-0 truncate font-mono text-sm text-subtle" title={displayPath}>{displayPath}</span>
      </div>

      <LocationPicker value={folderPath} onChange={(location) => void openDraftAt(location)} />
    </header>
  </BlurFade>

  {#if personas.length > 0}
    <BlurFade delay={0.08} duration={0.4} offset={8}>
      <section class="flex flex-col gap-2.5">
        <h2 class="m-0 text-xs font-semibold tracking-wide text-muted uppercase">Who should work on this?</h2>
        <div role="radiogroup" aria-label="Persona" class="grid grid-cols-1 gap-3 sm:grid-cols-2">
          {#each personaCards as card (card.label)}
            {@const selected = card.name === selectedAgent}
            <Button
              variant="default"
              role="radio"
              aria-checked={selected}
              disabled={personaDisabled}
              class={cn(
                'relative h-auto flex-col items-start justify-start gap-1 overflow-hidden px-3.5 py-3 text-left font-normal whitespace-normal',
                selected &&
                  'border-accent before:pointer-events-none before:absolute before:inset-0 before:bg-accent-bg hover:border-accent'
              )}
              onclick={() => !selected && onSelectPersona(card.name)}
            >
              <span class="relative flex items-center gap-1.5 text-sm font-semibold text-bright">
                <Icon icon={UserIcon} size={14} class="shrink-0 text-muted" />
                <span>{card.label}</span>
              </span>
              {#if card.description}
                <span class="relative line-clamp-2 text-xs text-muted">{card.description}</span>
              {/if}
            </Button>
          {/each}
        </div>
        <p class="font-mono text-xs text-subtle">
          New chats here start with this agent. Switch per chat from the composer.
        </p>
      </section>
    </BlurFade>
  {/if}

  {#if catalogMessage}
    <BlurFade delay={0.22} duration={0.4} offset={8}>
      <Alert.Root variant={catalogError ? 'danger' : 'info'} class="flex items-center justify-between gap-3">
        <Alert.Description>{catalogMessage}</Alert.Description>
        {#if catalogError}
          <Button size="sm" onclick={() => openSettingsPage('providers')}>Sign In</Button>
        {/if}
      </Alert.Root>
    </BlurFade>
  {/if}
</div>
