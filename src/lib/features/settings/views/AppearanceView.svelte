<!--
  @component
  AppearanceView — theme polarity, light/dark 3-color palettes, webview zoom,
  the sidebar usage gauge, and typography.

  Theme palettes live in `~/.config/axome/theme.jsonc` so Nix, Home Manager,
  or Matugen can manage colors independently of `settings.jsonc`.
-->

<script lang="ts">
  import { platform } from '$lib/platform'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import { Input, NumberInput } from '$lib/components/ui/input'
  import { Select } from '$lib/components/ui/select'
  import { Slider } from '$lib/components/ui/slider'
  import { Switch } from '$lib/components/ui/switch'
  import * as Tabs from '$lib/components/ui/tabs'
  import Icon from '$lib/icons/Icon.svelte'
  import { getZoomLevel, zoomIn, zoomOut, zoomReset } from '$lib/features/app-shell/zoom/state.svelte'
  import { BUNDLED_BACKGROUNDS, getBundledBackground, isBundledBackground } from '$lib/features/backgrounds/bundled'
  import {
    DEFAULT_BACKGROUND,
    MAX_BACKGROUND_OPACITY,
    MIN_BACKGROUND_OPACITY,
    NONE_BACKGROUND,
    RANDOM_BACKGROUND
  } from '$lib/features/backgrounds/sandbox'
  import {
    getBackgroundEntries,
    getBackgroundError,
    getBackgroundErrors,
    getBackgroundOpacity,
    getBackgroundSetting,
    isBackgroundsLoaded,
    setBackgroundOpacity,
    setBackgroundSetting
  } from '$lib/features/backgrounds/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { closeSettings } from '$lib/features/settings/dialog/state.svelte'
  import {
    getDesktopSettings,
    patchWindowSettings,
    saveTypographySettings
  } from '$lib/features/settings/state/settings.svelte'
  import { MAX_FONT_SIZE, MIN_FONT_SIZE } from '$lib/features/settings/state/typography.svelte'
  import { getActiveThemeSlot, getThemeFilePayload, getThemeMode, setThemeMode } from '$lib/features/theme/state.svelte'
  import { startBackgroundCreatorChat } from '$lib/features/workbench/state.svelte'
  import type { ThemeMode, WindowSettings } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { ComputerIcon, Moon02Icon, SparklesIcon, Sun01Icon } from '@hugeicons/core-free-icons'
  import { createAutoSaver } from './autoSaver.svelte'
  import SettingGroup from '../dialog/SettingGroup.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import ThemePaletteCard from './ThemePaletteCard.svelte'

  let zoom = $derived(getZoomLevel())
  let desktop = $derived(getDesktopSettings())
  let themeMode = $derived(getThemeMode())
  let activeSlot = $derived(getActiveThemeSlot())
  let themePayload = $derived(getThemeFilePayload())
  let background = $derived(getBackgroundSetting())
  let backgroundOpacity = $derived(getBackgroundOpacity())
  let backgroundEntries = $derived(getBackgroundEntries())
  let opacityDraft = $state<number | null>(null)
  let displayOpacity = $derived(opacityDraft ?? backgroundOpacity)
  let showApplet = $derived(desktop?.window.showSubscriptionsApplet ?? true)
  let warnAt = $derived(desktop?.window.subscriptionsWarnAt ?? null)

  let backgroundOptions = $derived.by(() => {
    const items = [
      ...BUNDLED_BACKGROUNDS.map((entry) => ({ value: entry.id, label: entry.name })),
      { value: RANDOM_BACKGROUND, label: 'Random (per chat)' },
      { value: NONE_BACKGROUND, label: 'None' },
      ...backgroundEntries.map((entry) => ({ value: entry.id, label: entry.name }))
    ]
    const isBuiltIn =
      background === NONE_BACKGROUND || background === RANDOM_BACKGROUND || isBundledBackground(background)
    if (!isBuiltIn && !backgroundEntries.some((entry) => entry.id === background)) {
      items.push({ value: background, label: `${background} (missing)` })
    }
    return items
  })

  let backgroundWarning = $derived.by(() => {
    if (background === RANDOM_BACKGROUND) {
      const broken = Object.entries(getBackgroundErrors())
      if (broken.length === 0) return null
      const [id, message] = broken[0]
      const label = getBundledBackground(id)?.name ?? id
      return `Skipped ${label} because it failed to run: ${message}`
    }
    if (background === NONE_BACKGROUND) return null
    const err = getBackgroundError(background)
    if (err) {
      const label = getBundledBackground(background)?.name ?? background
      if (background === DEFAULT_BACKGROUND) return `${label} failed to run: ${err}`
      return `${label} failed to run and fell back to Tidal Stipple: ${err}`
    }
    if (
      !isBundledBackground(background) &&
      isBackgroundsLoaded() &&
      !backgroundEntries.some((entry) => entry.id === background)
    ) {
      return `${background} was not found in your backgrounds folder, so Axome fell back to Tidal Stipple.`
    }
    return null
  })

  const WARN_OPTIONS = [
    { value: '70', label: '70% of a window' },
    { value: '80', label: '80% of a window' },
    { value: '90', label: '90% of a window' },
    { value: 'off', label: 'Off' }
  ]

  function saveWindowSettings(patch: Partial<WindowSettings>): void {
    void patchWindowSettings(patch).catch((cause) =>
      notify.error('Failed to save appearance settings', getErrorMessage(cause))
    )
  }

  function handleThemeMode(value: string): void {
    if (value !== 'system' && value !== 'light' && value !== 'dark') return
    void setThemeMode(value as ThemeMode).catch((cause) =>
      notify.error('Failed to save theme mode', getErrorMessage(cause))
    )
  }

  function openThemeFile(): void {
    void platform.native?.theme
      .openGlobalFile()
      .catch((cause) => notify.error('Failed to open theme.jsonc', getErrorMessage(cause)))
  }

  function openBackgroundsFolder(): void {
    void platform.native?.backgrounds
      .openDir()
      .catch((cause) => notify.error('Failed to open backgrounds folder', getErrorMessage(cause)))
  }

  function handleBackgroundChange(next: string): void {
    void setBackgroundSetting(next).catch((cause) =>
      notify.error('Failed to save background setting', getErrorMessage(cause))
    )
  }

  function handleBackgroundOpacity(next: number): void {
    opacityDraft = next
    saver.schedule('background-opacity', async () => {
      try {
        await setBackgroundOpacity(next)
      } catch (cause) {
        notify.error('Failed to save background opacity', getErrorMessage(cause))
      } finally {
        if (opacityDraft === next) opacityDraft = null
      }
    })
  }

  function createBackgroundWithAxo(): void {
    closeSettings()
    void startBackgroundCreatorChat()
  }

  type Draft = {
    uiFont: string
    codeFont: string
    codeSize: number | string
    terminalFont: string
    terminalSize: number | string
  }
  let draft = $state<Draft | null>(null)
  let values = $derived(
    draft ?? {
      uiFont: desktop?.typography.uiFontFamily ?? '',
      codeFont: desktop?.typography.codeFontFamily ?? '',
      codeSize: desktop?.typography.codeFontSize ?? '',
      terminalFont: desktop?.typography.terminalFontFamily ?? '',
      terminalSize: desktop?.typography.terminalFontSize ?? ''
    }
  )

  const saver = createAutoSaver()

  /** Empty or non-numeric input reads as unset; anything else clamps into the schema's range. */
  function fontSize(value: number | string | null): number | null {
    const size = value === '' || value == null ? NaN : Number(value)
    if (!Number.isFinite(size)) return null
    return Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, Math.round(size)))
  }

  function schedule() {
    const current = getDesktopSettings()?.typography
    if (!current) return
    const next = {
      uiFontFamily: values.uiFont.trim(),
      codeFontFamily: values.codeFont.trim(),
      codeFontSize: fontSize(values.codeSize) ?? current.codeFontSize,
      terminalFontFamily: values.terminalFont.trim() || null,
      terminalFontSize: fontSize(values.terminalSize)
    }
    saver.schedule('typography', async () => {
      try {
        await saveTypographySettings(next)
      } catch (error) {
        notify.error('Failed to save typography settings', getErrorMessage(error))
      }
    })
  }
</script>

<SettingsSection
  title="Theme"
  description="Pick three colors for each mode and the rest of the interface follows. Stored in theme.jsonc so Nix or Matugen can manage colors separately from settings.jsonc."
>
  {#snippet actions()}
    {#if platform.native}
      <Button size="xs" variant="ghost" onclick={openThemeFile}>Open theme.jsonc</Button>
    {/if}
  {/snippet}

  <SettingRow label="Mode" description="Follow your system theme or lock Light or Dark." as="div">
    <Tabs.Root value={themeMode} onValueChange={handleThemeMode}>
      <Tabs.List class="rounded-lg">
        <Tabs.Trigger value="system" disabled={!desktop} class="flex items-center gap-1.5 px-2.5 py-1.5">
          <Icon icon={ComputerIcon} size={14} />
          <span>System</span>
        </Tabs.Trigger>
        <Tabs.Trigger value="light" disabled={!desktop} class="flex items-center gap-1.5 px-2.5 py-1.5">
          <Icon icon={Sun01Icon} size={14} />
          <span>Light</span>
        </Tabs.Trigger>
        <Tabs.Trigger value="dark" disabled={!desktop} class="flex items-center gap-1.5 px-2.5 py-1.5">
          <Icon icon={Moon02Icon} size={14} />
          <span>Dark</span>
        </Tabs.Trigger>
      </Tabs.List>
    </Tabs.Root>
  </SettingRow>

  {#if themePayload.readOnly}
    <Alert.Root variant="info">
      <Alert.Description>
        Theme colors are managed externally because <code class="font-mono">{themePayload.path}</code> is read-only. Changes
        written to that file reload automatically.
      </Alert.Description>
    </Alert.Root>
  {/if}

  {#if themeMode !== 'dark'}
    <div class="flex flex-col gap-3">
      <h3 class="text-sm font-medium text-bright">Light Theme</h3>
      <ThemePaletteCard polarity="light" disabled={themePayload.readOnly} defaultPreviewOpen={activeSlot === 'light'} />
    </div>
  {/if}

  {#if themeMode !== 'light'}
    <div class="flex flex-col gap-3">
      <h3 class="text-sm font-medium text-bright">Dark Theme</h3>
      <ThemePaletteCard polarity="dark" disabled={themePayload.readOnly} defaultPreviewOpen={activeSlot === 'dark'} />
    </div>
  {/if}
</SettingsSection>

<SettingsSection
  title="Chat background"
  description="Ambient canvas behind every chat. Drop self-contained .html files into your backgrounds folder or ask Axo to build one."
>
  {#snippet actions()}
    {#if platform.native}
      <Button size="xs" variant="ghost" onclick={openBackgroundsFolder}>Open folder</Button>
    {/if}
  {/snippet}

  <SettingRow
    label="Effect"
    description="Random picks a stable effect per chat across all built-in and custom backgrounds."
    as="div"
  >
    <Select
      class="w-48 shrink-0"
      aria-label="Chat background"
      value={background}
      disabled={!desktop}
      items={backgroundOptions}
      onValueChange={handleBackgroundChange}
    />
  </SettingRow>

  <SettingGroup disabled={background === NONE_BACKGROUND}>
    <SettingRow label="Opacity" description="Dial down busier custom effects without editing their code." as="div">
      <div class="flex items-center gap-3">
        <Slider
          class="w-40"
          aria-label="Chat background opacity"
          value={displayOpacity}
          min={MIN_BACKGROUND_OPACITY}
          max={MAX_BACKGROUND_OPACITY}
          step={5}
          disabled={!desktop || background === NONE_BACKGROUND}
          onValueChange={handleBackgroundOpacity}
        />
        <span class="w-10 text-right font-mono text-sm text-fg">{displayOpacity}%</span>
      </div>
    </SettingRow>
  </SettingGroup>

  <SettingRow
    label="Custom background"
    description="Start a Space chat with Axo to design and install a custom effect."
    as="div"
  >
    <Button size="sm" variant="outline" disabled={!desktop} onclick={createBackgroundWithAxo}>
      <Icon icon={SparklesIcon} size={14} />
      <span>Create with Axo</span>
    </Button>
  </SettingRow>

  {#if backgroundWarning}
    <Alert.Root variant="warning">
      <Alert.Description>{backgroundWarning}</Alert.Description>
    </Alert.Root>
  {/if}
</SettingsSection>

<SettingsSection title="Interface">
  {#if platform.native}
    <SettingRow label="Webview scale" description="Useful on HiDPI displays where native px sizes feel small." as="div">
      <Button size="sm" variant="outline" onclick={zoomOut} disabled={zoom <= 0.5}>−</Button>
      <span class="w-14 text-center font-mono text-sm text-fg">{Math.round(zoom * 100)}%</span>
      <Button size="sm" variant="outline" onclick={zoomIn} disabled={zoom >= 2.0}>+</Button>
      <Button size="sm" variant="ghost" onclick={zoomReset} disabled={zoom === 1.0}>Reset</Button>
    </SettingRow>
  {/if}

  <SettingRow
    label="Show the Subscriptions applet"
    description="A usage gauge at the foot of the sidebar rail, next to Nix and Notifications. Hidden when no usage-reporting account is signed in."
  >
    <Switch
      aria-label="Show the Subscriptions applet"
      checked={showApplet}
      disabled={!desktop}
      onCheckedChange={(checked) => saveWindowSettings({ showSubscriptionsApplet: checked })}
    />
  </SettingRow>
  <SettingGroup disabled={!showApplet}>
    <SettingRow label="Warn at" description="The applet gauge turns amber and gets a dot from this point.">
      <Select
        class="w-44 shrink-0"
        aria-label="Warn at"
        value={warnAt === null ? 'off' : String(warnAt)}
        disabled={!desktop}
        items={WARN_OPTIONS}
        onValueChange={(next) =>
          saveWindowSettings({
            subscriptionsWarnAt: next === 'off' ? null : Number(next)
          })}
      />
    </SettingRow>
  </SettingGroup>
</SettingsSection>

<SettingsSection
  title="Typography"
  description="Any installed font name. Bundled fonts fill in for names that are not installed."
>
  <SettingRow label="Interface font">
    <Input
      class="w-64"
      value={values.uiFont}
      oninput={(event) => {
        draft = { ...values, uiFont: event.currentTarget.value }
        schedule()
      }}
      placeholder="Paper Mono UI"
      disabled={!desktop}
    />
  </SettingRow>

  <SettingRow label="Code font" description="Also covers diffs and monospace interface text.">
    <Input
      class="w-64"
      value={values.codeFont}
      oninput={(event) => {
        draft = { ...values, codeFont: event.currentTarget.value }
        schedule()
      }}
      placeholder="Paper Mono"
      disabled={!desktop}
    />
  </SettingRow>

  <SettingRow label="Code font size">
    <NumberInput
      unit="px"
      min={MIN_FONT_SIZE}
      max={MAX_FONT_SIZE}
      value={values.codeSize}
      oninput={(event) => {
        draft = { ...values, codeSize: event.currentTarget.value }
        schedule()
      }}
      disabled={!desktop}
    />
  </SettingRow>

  <SettingRow label="Terminal font" description="Leave empty to follow the code font.">
    <Input
      class="w-64"
      value={values.terminalFont}
      oninput={(event) => {
        draft = { ...values, terminalFont: event.currentTarget.value }
        schedule()
      }}
      placeholder={values.codeFont.trim() || 'Paper Mono'}
      disabled={!desktop}
    />
  </SettingRow>

  <SettingRow label="Terminal font size" description="Leave empty to follow the code font size.">
    <NumberInput
      unit="px"
      min={MIN_FONT_SIZE}
      max={MAX_FONT_SIZE}
      value={values.terminalSize}
      oninput={(event) => {
        draft = { ...values, terminalSize: event.currentTarget.value }
        schedule()
      }}
      placeholder={String(fontSize(values.codeSize) ?? 13)}
      disabled={!desktop}
    />
  </SettingRow>
</SettingsSection>
