<!--
  @component
  WindowView — folder browsing and window chrome.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { selectFolder } from '$lib/features/browser/state.svelte'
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

<SettingsSection title="Window">
  <SettingRow label="Use system window decorations" description="Show the OS-provided title bar and window controls.">
    <Switch checked={usesSystemDecorations()} disabled={!desktop} onCheckedChange={setSystemDecorations} />
  </SettingRow>
</SettingsSection>
