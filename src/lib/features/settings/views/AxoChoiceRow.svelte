<script lang="ts">
  import { Select } from '$lib/components/ui/select'
  import SettingRow from '../dialog/SettingRow.svelte'
  import type { AxoFields } from './axoFields.svelte'
  let {
    fields,
    path,
    label,
    description,
    value,
    choices
  }: {
    fields: AxoFields
    path: string[]
    label: string
    description?: string
    value: string
    /** Saved values, or values with the words shown for them. */
    choices: readonly (string | { value: string; label: string })[]
  } = $props()
</script>

<SettingRow {label} {description}>
  <Select {value} disabled={!fields.settings} onValueChange={(next) => fields.save(path, next)} items={choices} />
</SettingRow>
