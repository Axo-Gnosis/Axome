<script lang="ts">
  import { NumberInput } from '$lib/components/ui/input'
  import SettingRow from '../dialog/SettingRow.svelte'
  import type { AxoFields } from './axoFields.svelte'
  let {
    fields,
    path,
    label,
    description,
    unit,
    value
  }: {
    fields: AxoFields
    path: string[]
    label: string
    description?: string
    unit?: string
    value: number | null
  } = $props()
</script>

<SettingRow {label} {description}>
  <NumberInput
    class={unit ? 'w-36' : undefined}
    {unit}
    min="0"
    step="1"
    value={fields.value(path, value)}
    disabled={!fields.settings}
    oninput={(event) => fields.number(path, event.currentTarget)}
    placeholder="Default"
  />
</SettingRow>
