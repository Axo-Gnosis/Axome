/**
 * pickerIntent — the keys every picker shares, read from its search field.
 *
 * DOM focus never leaves the field, but the keyboard is in one of two places:
 * - typing (`steer` false, with text in the field): ← → Home End are the text's
 * - steering (`steer` true, or an empty field), after ↑ ↓ or a click on a row: ← → go out and in,
 *   and Home End move to the first and last row. Typing, or a click in the field, is
 *   what takes the keyboard back to the text; the caller tracks which place it is in.
 * ↑ ↓ PgUp PgDn always move, ⌫ on an empty field goes out, Enter acts.
 * Tab is not a picker key and is left to the browser's focus order.
 *
 * @param event - keydown from the search field
 * @param field - the search field, for its text
 * @param steer - the keyboard is on the rows, not the text
 */

import { logicalKey } from '$lib/utils/keyboardEvent'

/** The height of every picker row (`h-7` on `PickerOption`); virtual lists and paging count by it. */
export const PICKER_ROW_HEIGHT_PX = 28

export function pageRows(listHeight: number): number {
  return Math.max(1, Math.floor(listHeight / PICKER_ROW_HEIGHT_PX) - 1)
}

export type PickerIntent = 'up' | 'down' | 'first' | 'last' | 'pageUp' | 'pageDown' | 'in' | 'out' | 'act'

export function pickerIntent(
  event: KeyboardEvent,
  field: Pick<HTMLInputElement, 'value'> | null,
  steer = false
): PickerIntent | null {
  if (event.isComposing || event.altKey || event.metaKey) return null
  const key = logicalKey(event)
  if (event.ctrlKey) {
    // Emacs-style line moves, as the model picker always had.
    if (key === 'n' || key === 'j') return 'down'
    if (key === 'p' || key === 'k') return 'up'
    return null
  }
  const text = field?.value ?? ''
  // Shift+← → extend a text selection, never move the picker.
  const rows = (steer || !text) && !event.shiftKey
  switch (key) {
    case 'ArrowDown':
      return 'down'
    case 'ArrowUp':
      return 'up'
    case 'PageDown':
      return 'pageDown'
    case 'PageUp':
      return 'pageUp'
    case 'Home':
      return steer || !text ? 'first' : null
    case 'End':
      return steer || !text ? 'last' : null
    case 'ArrowRight':
      return rows ? 'in' : null
    case 'ArrowLeft':
      return rows ? 'out' : null
    case 'Backspace':
      return text ? null : 'out'
    case 'Enter':
      return 'act'
    default:
      return null
  }
}

/** Index `intent` lands on among `count` rows, skipping rows `skip` rules out; -1 when none. */
export function stepIndex(
  intent: 'up' | 'down' | 'first' | 'last' | 'pageUp' | 'pageDown',
  from: number,
  count: number,
  skip: (index: number) => boolean,
  page = 10
): number {
  if (count === 0) return -1
  const start =
    intent === 'first'
      ? 0
      : intent === 'last'
        ? count - 1
        : intent === 'pageDown'
          ? Math.min(count - 1, Math.max(from, 0) + page)
          : intent === 'pageUp'
            ? Math.max(0, from - page)
            : from + (intent === 'down' ? 1 : -1)
  // Headings and disabled rows are passed over in the direction of travel; at an edge, look back.
  const step = intent === 'up' || intent === 'pageUp' || intent === 'last' ? -1 : 1
  for (const direction of [step, -step]) {
    for (let index = Math.max(0, Math.min(count - 1, start)); index >= 0 && index < count; index += direction) {
      if (!skip(index)) return index
    }
    if (intent === 'up' || intent === 'down') break
  }
  return intent === 'up' || intent === 'down' ? from : -1
}
