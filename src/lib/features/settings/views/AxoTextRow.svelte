<script lang="ts">
  import { Input } from '$lib/components/ui/input'
  import PathField from '../dialog/PathField.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import type { AxoFields } from './axoFields.svelte'

  let {
    fields,
    path,
    label,
    value,
    placeholder,
    description,
    browse = false
  }: {
    fields: AxoFields
    path: string[]
    label: string
    value: string | null
    placeholder: string
    description?: string
    /** The value is a folder on the settings' machine: offer Browse beside the field. */
    browse?: boolean
  } = $props()

  function save(text: string) {
    fields.save(path, text.trim() || null, text)
  }
</script>

{#if browse}
  <SettingRow {label} {description} stacked as="div">
    <PathField
      aria-label={label}
      value={String(fields.value(path, value))}
      host={fields.host}
      {placeholder}
      disabled={!fields.settings}
      onchange={save}
    />
  </SettingRow>
{:else}
  <SettingRow {label} {description} stacked>
    <Input
      value={fields.value(path, value)}
      {placeholder}
      disabled={!fields.settings}
      oninput={(event) => save(event.currentTarget.value)}
    />
  </SettingRow>
{/if}
