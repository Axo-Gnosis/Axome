<script lang="ts">
  import { Switch } from '$lib/components/ui/switch'
  import { setSystemDecorations, usesSystemDecorations } from '$lib/features/app-shell/windowDecorations.svelte'
  import { getDesktopSettings } from '$lib/features/settings/state/settings.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let desktop = $derived(getDesktopSettings())
</script>

<SettingsSection title="Window">
  <SettingRow label="Use system window decorations" description="Show the OS-provided title bar and window controls.">
    <Switch checked={usesSystemDecorations()} disabled={!desktop} onCheckedChange={setSystemDecorations} />
  </SettingRow>
</SettingsSection>
