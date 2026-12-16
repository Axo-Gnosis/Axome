<!--
  @component
  ModelRuleEditor — a scope's Allow and Block regex rule lists. Global rules (ProvidersView,
  `provider` null) match `provider/model` selectors; a provider's rules (ProviderDetail) match
  its bare model ids.
-->

<script lang="ts">
  import type { AxoModelRuleList, AxoModelRuleOp, AxoModelRuleSide } from '$lib/types/backend'
  import ModelRuleList from './ModelRuleList.svelte'

  let {
    host,
    rules,
    provider,
    providers = [],
    corpus,
    total,
    disabled = false,
    onEdit
  }: {
    host: string | null
    rules: AxoModelRuleList
    /** The provider these rules belong to; null for the global rules. */
    provider: string | null
    /** For global rules, the providers whose models the previews count. */
    providers?: readonly string[]
    /** Changes identity whenever the counted models may have changed. */
    corpus: unknown
    total: number | null
    disabled?: boolean
    /** Saves one edit; resolves to why it was rejected, or null once saved. */
    onEdit: (side: AxoModelRuleSide, op: AxoModelRuleOp, pattern: string) => Promise<string | null>
  } = $props()

  const copy = $derived(
    provider === null
      ? {
          allow: 'Optional. When set, only matching models are shown, on every provider.',
          block: 'Always hidden across all providers, even if allowed above or ticked.',
          allowPlaceholder: '^(anthropic-auth|openai-codex)/',
          blockPlaceholder: '-202\\d{5}$ or (preview|beta)'
        }
      : {
          allow: 'Optional. When set, only matching model IDs on this provider are shown.',
          block: 'Always hidden on this provider, even if matched by an Allow rule or ticked.',
          allowPlaceholder: ':free$ or ^(claude|gemini)-',
          blockPlaceholder: '(preview|beta) or -202\\d{5}$'
        }
  )
</script>

<div class="flex flex-col gap-5">
  <ModelRuleList
    {host}
    side="allow"
    label="Allow rules"
    description={copy.allow}
    placeholder={copy.allowPlaceholder}
    entries={rules.allow}
    {provider}
    {providers}
    {corpus}
    {total}
    {disabled}
    onEdit={(op, pattern) => onEdit('allow', op, pattern)}
  />
  <ModelRuleList
    {host}
    side="block"
    label="Block rules"
    description={copy.block}
    placeholder={copy.blockPlaceholder}
    entries={rules.block}
    {provider}
    {providers}
    {corpus}
    {total}
    {disabled}
    onEdit={(op, pattern) => onEdit('block', op, pattern)}
  />
</div>
