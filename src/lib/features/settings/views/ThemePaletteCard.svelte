<!--
  @component
  ThemePaletteCard — 3-color palette editor (Preset, Background, Foreground, Accent)
  plus a collapsible live Code Preview rendered in that palette's own derived tokens.
-->

<script lang="ts">
  import { onDestroy, untrack } from 'svelte'
  import { IconButton } from '$lib/components/ui/button'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { Select } from '$lib/components/ui/select'
  import Icon from '$lib/icons/Icon.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { normalizeHex } from '$lib/features/theme/color'
  import { deriveTheme } from '$lib/features/theme/derive'
  import {
    defaultPresetForPolarity,
    findPresetById,
    matchPresetByColors,
    presetsForPolarity,
    presetToPalette,
    type ThemePolarity
  } from '$lib/features/theme/presets'
  import {
    getActiveThemeSlot,
    getDerivedTheme,
    getPersistedThemePalette,
    getThemePalette,
    hasThemePreview,
    saveThemePalette,
    setThemePreview
  } from '$lib/features/theme/state.svelte'
  import type { ThemePalette } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { highlightSpans, type HighlightSpan } from '$lib/utils/syntaxHighlight'
  import { ArrowTurnBackwardIcon } from '@hugeicons/core-free-icons'
  import { createAutoSaver } from './autoSaver.svelte'

  const PREVIEW_CODE = `// Greet a user by name
const greet = (name: string) => {
  return \`Hello, \${name}!\`;
};`

  type SeedKey = 'background' | 'foreground' | 'accent'

  const COLOR_ROWS: readonly { key: SeedKey; label: string }[] = [
    { key: 'background', label: 'Background' },
    { key: 'foreground', label: 'Foreground' },
    { key: 'accent', label: 'Accent' }
  ]

  let {
    polarity,
    disabled = false,
    defaultPreviewOpen = false
  }: {
    polarity: ThemePolarity
    disabled?: boolean
    defaultPreviewOpen?: boolean
  } = $props()

  const saver = createAutoSaver()
  let previewOpen = $state(untrack(() => defaultPreviewOpen))
  let hexInput = $state<Partial<Record<SeedKey, string>>>({})
  let spans = $state.raw<HighlightSpan[] | null>(null)
  let previewSeq = 0

  const persisted = $derived(getPersistedThemePalette(polarity))
  const current = $derived(getThemePalette(polarity))
  const presets = $derived(presetsForPolarity(polarity))
  const defaultPreset = $derived(defaultPresetForPolarity(polarity))
  const matchedPreset = $derived(matchPresetByColors(polarity, current))

  const selectValue = $derived(matchedPreset ? matchedPreset.id : 'custom')

  const selectItems = $derived.by(() => {
    const items = presets.map((preset) => ({ value: preset.id, label: preset.label }))
    if (!matchedPreset) items.push({ value: 'custom', label: 'Custom' })
    return items
  })

  const canReset = $derived(
    !disabled &&
      (normalizeHex(current.background) !== defaultPreset.background ||
        normalizeHex(current.foreground) !== defaultPreset.foreground ||
        normalizeHex(current.accent) !== defaultPreset.accent)
  )

  const previewStyle = $derived.by(() => {
    if (!previewOpen) return ''
    const cssVars =
      polarity === getActiveThemeSlot() ? getDerivedTheme().cssVars : deriveTheme(current, polarity).cssVars
    return Object.entries(cssVars)
      .map(([k, v]) => `${k}: ${v}`)
      .join('; ')
  })

  // Clear local hex drafts once external state (e.g. Matugen/Nix reload) updates the saved palette.
  $effect(() => {
    void persisted.background
    void persisted.foreground
    void persisted.accent
    if (!hasThemePreview(polarity)) {
      hexInput = {}
    }
  })

  $effect(() => {
    if (!previewOpen || spans) return
    let cancelled = false
    void highlightSpans(PREVIEW_CODE, 'typescript').then((result) => {
      if (!cancelled) spans = result
    })
    return () => {
      cancelled = true
    }
  })

  onDestroy(() => {
    setThemePreview(polarity, null)
  })

  function commit(next: ThemePalette, immediate = false) {
    const seq = ++previewSeq
    setThemePreview(polarity, next)
    const run = async () => {
      try {
        await saveThemePalette(polarity, next)
      } catch (error) {
        notify.error('Failed to save theme', getErrorMessage(error))
      } finally {
        if (seq === previewSeq) {
          setThemePreview(polarity, null)
        }
      }
    }
    if (immediate) {
      saver.runNow('palette', run)
    } else {
      saver.schedule('palette', run)
    }
  }

  function selectPreset(id: string) {
    const preset = findPresetById(polarity, id)
    if (!preset) return
    hexInput = {}
    commit(presetToPalette(preset), true)
  }

  function resetToDefault() {
    hexInput = {}
    commit(presetToPalette(defaultPreset), true)
  }

  function updateColor(key: SeedKey, hex: string, immediate = false) {
    const normalized = normalizeHex(hex)
    if (!normalized) return
    if (!immediate && normalized === current[key]) return
    if (immediate && normalized === persisted[key] && !hasThemePreview(polarity)) return
    commit({ ...current, [key]: normalized }, immediate)
  }

  function handleHexInput(key: SeedKey, raw: string) {
    hexInput = { ...hexInput, [key]: raw }
    const normalized = normalizeHex(raw)
    if (normalized) updateColor(key, normalized, false)
  }

  function handleHexBlur(key: SeedKey) {
    const raw = hexInput[key]
    if (raw === undefined) return
    const normalized = normalizeHex(raw)
    const nextInput = { ...hexInput }
    delete nextInput[key]
    hexInput = nextInput
    if (normalized) {
      updateColor(key, normalized, true)
    }
  }
</script>

<div class="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-surface">
  <div class="flex items-center justify-between gap-4 px-4 py-3">
    <span class="text-base text-fg">Preset</span>
    <div class="flex items-center gap-2">
      {#if canReset}
        <IconButton tooltip="Reset to {defaultPreset.label}" onclick={resetToDefault}>
          <Icon icon={ArrowTurnBackwardIcon} size={15} />
        </IconButton>
      {/if}
      <Select
        class="w-44 shrink-0"
        aria-label="{polarity === 'light' ? 'Light' : 'Dark'} theme preset"
        value={selectValue}
        {disabled}
        items={selectItems}
        onValueChange={selectPreset}
      />
    </div>
  </div>

  {#each COLOR_ROWS as row (row.key)}
    {@const value = current[row.key]}
    {@const textValue = hexInput[row.key] ?? value.toUpperCase()}
    <div class="flex items-center justify-between gap-4 px-4 py-3">
      <span class="text-base text-fg">{row.label}</span>
      <div
        class="flex items-center gap-2 rounded-full border border-edge bg-ground px-2.5 py-1 transition-colors focus-within:border-accent"
      >
        <label
          class="relative flex size-4.5 shrink-0 cursor-pointer items-center justify-center overflow-hidden rounded-sm border border-edge-strong"
          class:opacity-50={disabled}
          class:cursor-not-allowed={disabled}
          style:background-color={value}
        >
          <input
            type="color"
            aria-label="{polarity === 'light' ? 'Light' : 'Dark'} {row.label.toLowerCase()} color"
            {value}
            {disabled}
            class="absolute inset-0 h-full w-full cursor-pointer opacity-0"
            oninput={(event) => {
              const nextHex = event.currentTarget.value
              const nextInput = { ...hexInput }
              delete nextInput[row.key]
              hexInput = nextInput
              updateColor(row.key, nextHex, false)
            }}
            onchange={(event) => updateColor(row.key, event.currentTarget.value, true)}
          />
        </label>
        <input
          type="text"
          spellcheck="false"
          aria-label="{polarity === 'light' ? 'Light' : 'Dark'} {row.label.toLowerCase()} hex"
          value={textValue}
          {disabled}
          maxlength={7}
          class="w-18 bg-transparent font-mono text-sm tracking-wide text-fg uppercase outline-none disabled:opacity-50"
          oninput={(event) => handleHexInput(row.key, event.currentTarget.value)}
          onblur={() => handleHexBlur(row.key)}
          onkeydown={(event) => {
            if (event.key === 'Enter') event.currentTarget.blur()
          }}
        />
      </div>
    </div>
  {/each}

  <div class="px-4 py-2.5">
    <button
      type="button"
      class="flex cursor-pointer items-center gap-1.5 text-sm text-muted transition-colors hover:text-fg focus-visible:shadow-focus-ring focus-visible:outline-none"
      aria-expanded={previewOpen}
      onclick={() => (previewOpen = !previewOpen)}
    >
      <span>Code Preview</span>
      <DisclosureChevron open={previewOpen} size={13} />
    </button>

    {#if previewOpen}
      <div
        class="mt-3 overflow-x-auto rounded-lg border p-3.5 font-mono text-sm leading-relaxed"
        style="{previewStyle}; background-color: var(--color-ground); border-color: var(--color-edge); color: var(--color-fg);"
      >
        <pre class="m-0 font-mono"><code
            >{#if spans}{#each spans as span}<span style:color={span.color}>{span.text}</span
                >{/each}{:else}{PREVIEW_CODE}{/if}</code
          ></pre>
      </div>
    {/if}
  </div>
</div>
