import { backend } from '$lib/api/backend'
import type { ChatSinks } from '$lib/api/client.streams'
import type { ChatModelCatalog } from '$lib/types/backend'
import { useScratchStorage } from './testStorage'
import assert from 'node:assert/strict'
import { test, type TestContext } from 'node:test'

// Bun loads these Svelte state modules without compiling runes.
const value = <T>(initial: T) => initial
const runes = {
  $state: Object.assign(value, { raw: value }),
  $derived: Object.assign(value, { by: <T>(read: () => T) => read() })
}
Object.assign(globalThis, runes)

const chats = await import('$lib/features/chat/registry')
const { clearAllNotifications, getNotifications } = await import('$lib/features/notifications/state.svelte')
const { clearFolderFocus } = await import('./focus.svelte')
const { getOpenItems, getSelectedItem, removeOpenItems, retainChat, selectOpenItem } =
  await import('./openItems.svelte')
const { flushWorkbench } = await import('./persistence')
const { openChat, openDraftAt } = await import('./state.svelte').finally(() => {
  for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
})

const folderPath = '/project'
const catalog: ChatModelCatalog = {
  models: [],
  roles: [],
  defaultModel: 'model',
  defaultThinking: 'off',
  defaultServiceTier: 'standard'
}

function workbench(t: TestContext) {
  Object.assign(globalThis, runes)
  t.mock.method(backend.folders, 'resolve', async (path: string) => ({ path }))
  t.mock.method(backend.folders, 'claim', async () => {})
  t.mock.method(backend.folders, 'release', async () => {})
  const restoreStorage = useScratchStorage()
  t.after(async () => {
    try {
      removeOpenItems(() => true)
      chats.releaseAllEntries()
      await clearFolderFocus(
        () => true,
        async () => {}
      )
      clearAllNotifications()
      flushWorkbench()
    } finally {
      restoreStorage()
      for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
    }
  })
}

test('a background draft whose session the service retired keeps its view, text and folder', async (t) => {
  workbench(t)
  t.mock.method(backend.chat, 'models', async () => catalog)
  let created = 0
  t.mock.method(backend.chat, 'create', async () => `session-${++created}`)
  const streams: ChatSinks[] = []
  t.mock.method(backend.chat, 'attach', (_params: unknown, sinks: ChatSinks) => {
    streams.push(sinks)
    return { ready: Promise.resolve(), dispose() {} }
  })

  const id = await openDraftAt(folderPath)
  assert.ok(id)
  const controller = chats.getController(id)!
  await controller.attach()
  const text = [{ type: 'text' as const, text: 'unsent' }]
  controller.draft = text
  const stored = await openChat({ folderPath: '/other', sessionId: 'stored' })

  streams[0].onEvent({ type: 'closed', message: '', missing: true })
  // Let the replacement session finish creating and attaching.
  await new Promise((resolve) => setTimeout(resolve, 0))

  assert.equal(chats.getController(id), controller)
  assert.equal(controller.draft, text)
  assert.equal(controller.folderPath, folderPath)
  assert.equal(created, 2)
  assert.equal(streams.length, 2)
  assert.deepEqual(
    getOpenItems().map((item) => [item.key, item.folderPath, item.sessionId]),
    [
      [stored, '/other', 'stored'],
      [id, folderPath, 'session-2']
    ]
  )
  assert.equal(getSelectedItem()?.key, stored)
  assert.deepEqual(getNotifications(), [])
})

test('a chat stream refused because the folder is gone keeps its view and offers Continue / Fork elsewhere', async (t) => {
  workbench(t)
  t.mock.method(backend.chat, 'models', async () => catalog)
  const streams: ChatSinks[] = []
  t.mock.method(backend.chat, 'attach', (_params: unknown, sinks: ChatSinks) => {
    streams.push(sinks)
    return { ready: Promise.resolve(), dispose() {} }
  })

  const id = await openChat({ folderPath, sessionId: 'stored' })
  assert.ok(id)
  const controller = chats.getController(id)!
  await controller.attach()
  streams[0].onEvent({ type: 'closed', message: 'Folder not found: /project', missing: false, folderMissing: true })
  await new Promise((resolve) => setTimeout(resolve, 0))

  assert.equal(controller.connection, 'closed')
  assert.deepEqual(
    getOpenItems().map((item) => [item.key, item.sessionId]),
    [[id, 'stored']]
  )
  assert.deepEqual(
    getNotifications().map((n) => [n.tone, n.title, n.actions?.map((action) => action.label)]),
    [['warning', 'Chat folder is gone', ['Continue elsewhere', 'Fork elsewhere']]]
  )
})
test('eviction takes the least recent view without unsent work, and never one with it', (t) => {
  workbench(t)
  const callbacks = { onSessionId() {}, onMissing() {}, onFolderMissing() {}, onInfo() {}, onChild() {} }
  const open = (sessionId: string) => {
    const item = retainChat(folderPath, sessionId)
    chats.ensureEntry(item, callbacks)
    selectOpenItem(item.key)
    return item.key
  }
  const sessions = () => getOpenItems().map((item) => item.sessionId)

  const typed = open('typed')
  const editing = open('editing')
  const seeded = open('seeded')
  chats.getController(typed)!.draft = [{ type: 'text', text: 'follow-up' }]
  chats.getController(editing)!.editing = { entryId: 'entry', anchor: null, parts: [] }
  chats.getController(seeded)!.offerSeed([{ type: 'text', text: 'seed' }])
  for (const n of [1, 2, 3, 4, 5]) open(`idle-${n}`)
  assert.equal(getOpenItems().length, 8)

  open('idle-6')
  assert.deepEqual(sessions(), ['idle-6', 'idle-5', 'idle-4', 'idle-3', 'idle-2', 'seeded', 'editing', 'typed'])

  for (const n of [2, 3, 4, 5, 6]) removeOpenItems((item) => item.sessionId === `idle-${n}`)
  for (const n of [7, 8, 9, 10, 11, 12]) {
    const key = open(`idle-${n}`)
    chats.getController(key)!.draft = [{ type: 'text', text: 'pending' }]
  }
  assert.equal(getOpenItems().length, 9)

  chats.getController(typed)!.draft = []
  open('idle-13')
  assert.equal(getOpenItems().length, 9)
  assert.ok(!sessions().includes('typed'))
})
