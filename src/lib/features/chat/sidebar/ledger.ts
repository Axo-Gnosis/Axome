import { fileRecords } from '$lib/features/chat/elements/tool/payload'
import type { ChatEntry } from '$lib/types/backend'

/** A recorded file access; `index` is the tool result's position in `entries`. */
export interface LedgerFile {
  path: string
  access: 'read' | 'modify'
  index: number
  unfinished: boolean
}

type EntryRecord = Omit<LedgerFile, 'index'>

// Entries are never mutated once appended, so each is parsed once; otherwise every appended
// entry re-reads every earlier tool result's details through the chat state proxy.
const parsed = new WeakMap<ChatEntry, EntryRecord[]>()

function entryRecords(entry: ChatEntry): EntryRecord[] {
  let records = parsed.get(entry)
  if (!records) {
    const { body } = entry
    records =
      body.kind === 'toolResult'
        ? fileRecords(body.details).map(({ ledger }) => ({
            path: ledger.path,
            access: ledger.access,
            unfinished: body.isError
          }))
        : []
    parsed.set(entry, records)
  }
  return records
}

/** Ledger records in transcript order. Paths are absolute host paths, `local://` files included. */
export function ledgerFiles(entries: ChatEntry[]): LedgerFile[] {
  const files: LedgerFile[] = []
  entries.forEach((entry, index) => {
    for (const record of entryRecords(entry)) files.push({ ...record, index })
  })
  return files
}
