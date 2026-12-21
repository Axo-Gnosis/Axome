<!--
  @component
  SelectorPicker — a form field for one saved axo selector: the model picker,
  writing the model with its effort and tier suffixes back as one string. The
  picker's footer shows the exact selector Use will save.
-->
<script lang="ts">
  import { notify } from '$lib/features/notifications/state.svelte'
  import type { ChatModel, ChatModelRole } from '$lib/types/backend'
  import ModelPicker, { type ModelChoice } from './ModelPicker.svelte'
  import { canonicalSelector, carriedTier, resolveSelector } from './selector'

  let {
    value,
    models,
    roles,
    none,
    modelLabel,
    disabled = false,
    class: className,
    onSelect
  }: {
    value: string
    models: ChatModel[]
    roles?: ChatModelRole[]
    none?: string
    modelLabel: string
    disabled?: boolean
    class?: string
    onSelect: (selector: string) => void
  } = $props()

  const parts = $derived(resolveSelector(value, models, roles)?.parts ?? null)

  /** The selector a choice saves as: '' clears the field, null when another model ID would take it. */
  function selectorFor(choice: ModelChoice): string | null {
    // The none row alone clears the field; with options it becomes a suffix-only selector.
    if (!choice.selector && choice.effort === undefined && choice.tier === undefined) return ''
    const chosen = resolveSelector(choice.selector, models, roles)
    const picked = chosen?.parts
    if (!picked) return null
    // Options the choice leaves alone carry over from the saved selector, as the picker showed them.
    const next = {
      model: picked.model,
      effort: choice.effort !== undefined ? choice.effort : (picked.effort ?? parts?.effort ?? null),
      tier:
        choice.tier !== undefined
          ? choice.tier
          : (picked.tier ??
            (picked.model === parts?.model ? parts.tier : carriedTier(parts?.tier ?? null, chosen?.model)))
    }
    return canonicalSelector(next, models, choice.selector)
  }

  function save(choice: ModelChoice) {
    const target = selectorFor(choice)
    if (target !== null) return onSelect(target)
    if (resolveSelector(choice.selector, models, roles))
      notify.error('Model options not saved', 'Another model ID takes precedence over this selector.')
  }
</script>

<ModelPicker
  label={modelLabel}
  class={className}
  {value}
  {models}
  {roles}
  {none}
  custom
  effortDefault="Default"
  tierDefault="Chat's tier"
  align="end"
  {disabled}
  preview={selectorFor}
  onSelect={save}
/>
