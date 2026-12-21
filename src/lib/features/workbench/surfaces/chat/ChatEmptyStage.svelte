<script lang="ts">
  import * as Alert from '$lib/components/ui/alert'
  import { BlurFade } from '$lib/components/ui/blur-fade'
  import { Button } from '$lib/components/ui/button'
  import { DEFAULT_PERSONA_DESCRIPTION } from '$lib/features/chat/format'
  import { openSettingsPage } from '$lib/features/settings/dialog/actions'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ChatAgentInfo } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { ArrowRight01Icon, ArrowUp01Icon, UserIcon } from '@hugeicons/core-free-icons'
  import { draftGreeting } from './greetings'

  let {
    ready,
    personas,
    selectedAgent,
    personaDisabled,
    onSelectPersona,
    catalogMessage
  }: {
    /** The chat's agents are known, so the headline can be chosen for what the stage shows. */
    ready: boolean
    personas: ChatAgentInfo[]
    selectedAgent: string | null
    personaDisabled: boolean
    onSelectPersona: (agent: string | null) => void
    catalogMessage: string | null
  } = $props()

  const greeting = $derived(ready ? draftGreeting(personas.length > 0) : null)

  // One row of cards; the rest wait behind "All agents".
  const ROW = 4
  let showAll = $state(false)

  const personaCards = $derived([
    { name: null, label: 'Default', description: DEFAULT_PERSONA_DESCRIPTION },
    ...personas.map((agent) => ({ name: agent.name, label: agent.name, description: agent.description }))
  ])
  const shownCards = $derived.by(() => {
    if (showAll || personaCards.length <= ROW) return personaCards
    const row = personaCards.slice(0, ROW)
    // The chosen agent is never hidden: it takes the row's last place.
    const chosen = personaCards.find((card) => card.name === selectedAgent)
    if (chosen && !row.includes(chosen)) row[ROW - 1] = chosen
    return row
  })
</script>

<!-- Sits on the composer: bottom-left of the transcript column, as wide as the input below it. -->
<div data-slot="chat-empty-stage" class="@container flex w-full flex-col gap-6 pb-3">
  {#if greeting}
    <BlurFade delay={0.04} duration={0.5} offset={10}>
      <header data-slot="chat-hero" class="flex min-w-0 flex-col gap-1">
        <h1 class="text-4xl font-bold text-bright">{greeting.header}</h1>
        <p class="text-base text-muted">{greeting.sub}</p>
      </header>
    </BlurFade>
  {/if}

  {#if personas.length > 0}
    <BlurFade delay={0.08} duration={0.4} offset={8}>
      <section class="flex flex-col gap-2.5">
        <div class="flex items-center justify-between gap-3">
          <h2 class="m-0 text-xs font-semibold tracking-wide text-muted uppercase">Who should work on this?</h2>
          {#if personaCards.length > ROW}
            <Button
              variant="text"
              size="xs"
              class="gap-1 p-0"
              aria-expanded={showAll}
              onclick={() => (showAll = !showAll)}
            >
              {showAll ? 'Fewer agents' : 'All agents'}
              <Icon icon={showAll ? ArrowUp01Icon : ArrowRight01Icon} size={12} />
            </Button>
          {/if}
        </div>
        <div role="radiogroup" aria-label="Persona" class="grid grid-cols-2 gap-2 @2xl:grid-cols-4">
          {#each shownCards as card (card.label)}
            {@const selected = card.name === selectedAgent}
            <Button
              variant="default"
              role="radio"
              aria-checked={selected}
              disabled={personaDisabled}
              class={cn(
                'relative h-auto min-w-0 flex-col items-stretch justify-start gap-1 overflow-hidden px-3 py-2.5 text-left font-normal whitespace-normal',
                selected &&
                  'border-accent before:pointer-events-none before:absolute before:inset-0 before:bg-accent-bg hover:border-accent'
              )}
              onclick={() => !selected && onSelectPersona(card.name)}
            >
              <span class="relative flex min-w-0 items-center gap-1.5 text-sm font-semibold text-bright">
                <Icon icon={UserIcon} size={14} class="shrink-0 text-muted" />
                <span class="truncate">{card.label}</span>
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
      <Alert.Root variant="danger" class="flex items-center justify-between gap-3">
        <Alert.Description>{catalogMessage}</Alert.Description>
        <Button size="sm" onclick={() => openSettingsPage('providers')}>Sign In</Button>
      </Alert.Root>
    </BlurFade>
  {/if}
</div>
