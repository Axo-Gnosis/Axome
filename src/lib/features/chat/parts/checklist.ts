import type { ChatPart } from '$lib/types/backend'

export const UNCHECKED = '- [ ] '
export const CHECKED = '- [x] '

export type Segment =
  | { kind: 'text'; text: string }
  /** `index` counts checks across the whole message. */
  | { kind: 'check'; checked: boolean; index: number }
  | { kind: 'part'; part: ChatPart }

/**
 * Splits a message into text, checklist markers and chips. A marker counts only at the start of a
 * line of the flattened message: its very start or right after a `\n`. Paste parts are never scanned.
 */
export function segments(parts: ChatPart[]): Segment[] {
  const out: Segment[] = []
  let lineStart = true
  let index = 0
  const pushText = (text: string) => {
    if (!text) return
    const last = out.at(-1)
    if (last?.kind === 'text') last.text += text
    else out.push({ kind: 'text', text })
  }
  for (const part of parts) {
    if (part.type !== 'text') {
      out.push({ kind: 'part', part })
      if (part.type === 'paste') lineStart = part.text ? part.text.endsWith('\n') : lineStart
      else lineStart = false
      continue
    }
    let rest = part.text
    while (rest) {
      if (lineStart && (rest.startsWith(UNCHECKED) || rest.startsWith(CHECKED))) {
        out.push({ kind: 'check', checked: rest.startsWith(CHECKED), index: index++ })
        rest = rest.slice(UNCHECKED.length)
      }
      const newline = rest.indexOf('\n')
      const line = newline === -1 ? rest : rest.slice(0, newline + 1)
      pushText(line)
      rest = rest.slice(line.length)
      lineStart = newline !== -1
    }
  }
  return out
}

/** Segments back to parts, consecutive text merged into one part. */
export function segmentParts(list: Segment[]): ChatPart[] {
  const parts: ChatPart[] = []
  for (const segment of list) {
    if (segment.kind === 'part') {
      parts.push(segment.part)
      continue
    }
    const text = segment.kind === 'text' ? segment.text : segment.checked ? CHECKED : UNCHECKED
    const last = parts.at(-1)
    if (last?.type === 'text') parts[parts.length - 1] = { type: 'text', text: last.text + text }
    else parts.push({ type: 'text', text })
  }
  return parts
}

/** The message with its `index`-th marker flipped. */
export function toggleCheck(parts: ChatPart[], index: number): ChatPart[] {
  return segmentParts(
    segments(parts).map((segment) =>
      segment.kind === 'check' && segment.index === index ? { ...segment, checked: !segment.checked } : segment
    )
  )
}

/** Checked and total markers; null when the message has none. */
export function checkProgress(parts: ChatPart[]): { done: number; total: number } | null {
  const checks = segments(parts).filter((segment) => segment.kind === 'check')
  return checks.length ? { done: checks.filter((check) => check.checked).length, total: checks.length } : null
}
