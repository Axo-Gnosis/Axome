<!--
  @component
  WindowView — folder browsing, window chrome and external-open routing preferences.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { selectFolder } from '$lib/features/browser/state.svelte'
  import { Select } from '$lib/components/ui/select'
  import { Switch } from '$lib/components/ui/switch'
  import { setSystemDecorations, usesSystemDecorations } from '$lib/features/app-shell/windowDecorations.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import type { WindowSettings } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { getDesktopSettings, patchWindowSettings } from '$lib/features/settings/state/settings.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let desktop = $derived(getDesktopSettings())

  function saveWindowSettings(patch: Partial<WindowSettings>): void {
    void patchWindowSettings(patch).catch((cause) =>
      notify.error('Failed to save window settings', getErrorMessage(cause))
    )
  }
</script>

<SettingsSection title="Folder Browser">
  <SettingRow label="Home Folder" as="div">
    {#snippet description()}
      <span class="block">The folder browser starts here by default.</span>
      <span class="block truncate font-mono">{desktop?.window.homeFolder ?? 'Not set'}</span>
    {/snippet}
    <Button
      size="sm"
      disabled={!desktop}
      onclick={async () => {
        const path = await selectFolder({ path: desktop?.window.homeFolder ?? (await backend.folders.home()) })
        if (path) saveWindowSettings({ homeFolder: path })
      }}>Choose…</Button
    >
    {#if desktop?.window.homeFolder}
      <Button size="sm" onclick={() => saveWindowSettings({ homeFolder: null })}>Clear</Button>
    {/if}
  </SettingRow>
</SettingsSection>

<SettingsSection title="External Open">
  <SettingRow
    label="Open Folders From External Applications"
    description="Choose which window handles folders opened from the OS or command line."
  >
    <Select
      class="w-44 shrink-0"
      value={desktop?.window.externalFolderOpenMode ?? 'newWindow'}
      disabled={!desktop}
      onValueChange={(next) =>
        void saveWindowSettings({
          externalFolderOpenMode: next
        })}
      items={[
        { value: 'newWindow', label: 'New window' },
        { value: 'focusedWindow', label: 'Focused window' }
      ]}
    />
  </SettingRow>

  <SettingRow
    label="Open Files From External Applications"
    description="Prefer a window already showing the file's folder, or choose another destination."
  >
    <Select
      class="w-56 shrink-0"
      value={desktop?.window.externalFileOpenMode ?? 'preferFolder'}
      disabled={!desktop}
      onValueChange={(next) =>
        void saveWindowSettings({
          externalFileOpenMode: next
        })}
      items={[
        { value: 'preferFolder', label: 'Prefer existing folder window' },
        { value: 'focusedWindow', label: 'Focused window' },
        { value: 'newWindow', label: 'New window' }
      ]}
    />
  </SettingRow>
</SettingsSection>

<SettingsSection title="Window">
  <SettingRow label="Use system window decorations" description="Show the OS-provided title bar and window controls.">
    <Switch checked={usesSystemDecorations()} disabled={!desktop} onCheckedChange={setSystemDecorations} />
  </SettingRow>
</SettingsSection>
