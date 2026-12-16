import type {
  AxoModelPolicyRules,
  AxoModelPolicyRulesWire,
  AxoModelRuleList,
  AxoModelRuleListWire
} from '$lib/types/backend'

function denseList(list: AxoModelRuleListWire | undefined): AxoModelRuleList {
  return { allow: list?.allow ?? [], block: list?.block ?? [] }
}

/** Fills the lists and provider map the host omits when empty, for the editors. */
export function denseModelRules(rules: AxoModelPolicyRulesWire): AxoModelPolicyRules {
  const providers = Object.entries(rules.providers ?? {}).map(([id, list]) => [id, denseList(list)])
  return { ...denseList(rules), providers: Object.fromEntries(providers) }
}

/** Total allow + block rules configured directly on one provider. */
export function providerRuleCount(providerId: string, rules: AxoModelPolicyRules): number {
  const entry = rules.providers[providerId]
  return entry ? entry.allow.length + entry.block.length : 0
}
