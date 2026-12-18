import type { ChatModel, ChatModelRole } from '$lib/types/backend'
import { wordMatcher } from '$lib/utils/queryTokens'

export type PickerRow =
  | { kind: 'heading'; key: string; label: string; via: string | null; origin: string | null; title?: string }
  | { kind: 'none'; key: string }
  | { kind: 'typed'; key: string; value: string }
  | { kind: 'role'; key: string; role: ChatModelRole }
  | { kind: 'model'; key: string; model: ChatModel }

/**
 * The picker's rows in display order: none, typed, roles, then models under a heading per provider.
 * Every typed word must appear in a row's text; rows keep catalog order.
 */
export function pickerRows(input: {
  models: readonly ChatModel[]
  roles?: readonly ChatModelRole[]
  none?: string
  /** The typed selector to offer as its own row, when it is valid and not listed. */
  typed: string | null
  search: string
}): PickerRow[] {
  const { models, roles, none, typed, search } = input
  const matches = wordMatcher(search)
  const rows: PickerRow[] = []
  if (none && matches('none', none)) rows.push({ kind: 'none', key: 'none' })
  if (typed !== null) rows.push({ kind: 'typed', key: 'typed', value: typed })

  const matchingRoles = roles?.filter((role) => matches('@' + role.name, role.name, role.model))
  if (matchingRoles?.length) {
    rows.push({ kind: 'heading', key: 'heading:roles', label: 'Roles', via: null, origin: null })
    for (const role of matchingRoles) rows.push({ kind: 'role', key: 'role:' + role.name, role })
  }

  for (const [provider, list] of Map.groupBy(models, (model) => model.provider)) {
    const matching = list.filter((model) =>
      matches(model.selector, model.name, model.provider, model.providerName, model.via, model.origin)
    )
    if (!matching.length) continue
    const { providerName, via, origin } = list[0]
    rows.push({
      kind: 'heading',
      key: 'heading:provider:' + provider,
      label: providerName,
      via,
      origin,
      title: provider
    })
    for (const model of matching) rows.push({ kind: 'model', key: 'model:' + model.selector, model })
  }
  return rows
}
