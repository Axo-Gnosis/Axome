import assert from 'node:assert/strict'
import test from 'node:test'
import type { ChatBoardMessage, ChatBoardParticipant, ChatBoardScope } from '$lib/types/backend'
import { loadRuneModule } from '$lib/utils/runeModule'
import type * as Board from './board.svelte'

const { BoardStore, applyBoardEvent, boardUnreadCount, getReceiptStatus, markBoardRead } = await loadRuneModule<
  typeof Board
>(import.meta, './board.svelte.ts')

const board: ChatBoardScope = { kind: 'board' }
const team: ChatBoardScope = { kind: 'team', ownerSessionId: 'root', teamId: 't1', name: 'Core' }

function msg(
  seq: number,
  id: string,
  scope: ChatBoardScope,
  recipients: ChatBoardMessage['recipients'] = [],
  text = `m${seq}`
): ChatBoardMessage {
  return {
    seq,
    id,
    atMs: seq * 1000,
    scope,
    from: { kind: 'user' },
    kind: 'message',
    wake: [],
    text,
    recipients
  }
}

const participant = (sessionId: string): ChatBoardParticipant => ({
  sessionId,
  label: sessionId
})

test('applyBoardEvent handles snapshot, participant, message dedup, O(1) receipt, unread, and closed', () => {
  const store = new BoardStore('/repo', 'root')
  const m1 = msg(1, 'm1', board, [{ sessionId: 'a', label: 'A', status: 'queued' }])
  const m2 = msg(2, 'm2', team)

  applyBoardEvent(store, {
    type: 'snapshot',
    snapshot: {
      rootSessionId: 'root',
      readOnly: false,
      participants: [participant('root')],
      messages: [m2, m1],
      hasMore: true
    }
  })

  assert.equal(store.loaded, true)
  assert.equal(store.readOnly, false)
  assert.equal(store.hasMore, true)
  assert.deepEqual(
    store.messages.map((m) => m.id),
    ['m1', 'm2']
  )
  assert.equal(boardUnreadCount(store), 2)

  markBoardRead(store)
  assert.equal(boardUnreadCount(store), 0)

  applyBoardEvent(store, {
    type: 'participant',
    participant: participant('a')
  })
  assert.equal(store.participants.get('a')?.label, 'a')

  const m3 = msg(3, 'm3', board, [{ sessionId: 'a', label: 'A', status: 'queued' }])
  applyBoardEvent(store, { type: 'message', message: m3 })
  applyBoardEvent(store, { type: 'message', message: m3 })
  assert.equal(store.messages.length, 3)
  assert.equal(boardUnreadCount(store), 1)

  applyBoardEvent(store, {
    type: 'receipt',
    messageId: 'm3',
    sessionId: 'a',
    status: 'delivered'
  })
  assert.equal(getReceiptStatus(store, 'm3', 'a', 'queued'), 'delivered')

  // A duplicate message delivery must not clobber a newer receipt status.
  applyBoardEvent(store, { type: 'message', message: m3 })
  assert.equal(getReceiptStatus(store, 'm3', 'a', 'queued'), 'delivered')

  applyBoardEvent(store, { type: 'closed', message: 'gone', missing: true })
  assert.equal(store.error, 'gone')
})
