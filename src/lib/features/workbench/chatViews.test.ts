import { backend } from '$lib/api/backend'
import { OUTCOME_UNKNOWN } from '$lib/api/client.protocol'
import type { ChatSinks } from '$lib/api/client.streams'
import { createAskDraft, parseAskBlocks } from '$lib/features/chat/elements/ask/askDocument'
import { installPlatform, type Platform } from '$lib/platform'
import type { ChatModelCatalog, ChatPart } from '$lib/types/backend'
import { useRunes, useScratchStorage } from './testStorage'
import assert from 'node:assert/strict'
import { test, type TestContext } from 'node:test'
import { setImmediate } from 'node:timers/promises'

using runes = { [Symbol.dispose]: useRunes() }
const chats = await import('$lib/features/chat/registry')
const { clearAllNotifications, getNotifications } = await import('$lib/features/notifications/state.svelte')
const { getPendingRequest, resolvePendingConfirm } = await import('$lib/features/confirm/service.svelte')
const { markChatDone, moveChat } = await import('./actions.svelte')
const { clearFolderFocus, getActiveFolderPath } = await import('./focus.svelte')
const {
  getDraft,
  getOpenItems,
  getRecoverableSeeds,
  getSelectedItem,
  getSelectionRevision,
  removeOpenItems,
  retainChat,
  selectOpenItem
} = await import('./openItems.svelte')
const { flushWorkbench } = await import('./persistence')
const {
  closeRightTab,
  closeRightTabs,
  getEffectivePaneLayout,
  getPaneLayout,
  getRightTab,
  getRightTabs,
  openAgentChatTab,
  openDiffTab,
  openTextTab,
  restoreRightPanes,
  revealChatPane,
  setPaneLayout,
  toggleChatExpanded,
  toggleTabsExpanded
} = await import('./rightPane.svelte')
const { agentChatEntryKey } = await import('./model')
const { chatsHomeLabel, initMachines } = await import('$lib/features/machines/state.svelte')
const { newChat, openChat, openFolder, openInFolder, openSeededChat, recoverSeed } = await import('./state.svelte')

const folderPath = '/project'
const catalog: ChatModelCatalog = {
  models: [],
  roles: [],
  defaultModel: 'model',
  defaultThinking: 'off',
  defaultServiceTier: 'standard',
  keepsServiceTier: false,
  personas: [],
  defaultAgent: null
}

function workbench(t: TestContext) {
  const restoreRunes = useRunes()
  installPlatform({ clientId: 'chat-views', native: null } as Platform)
  const resolve = t.mock.method(backend.folders, 'resolve', async (path: string) => ({ path }))
  const claim = t.mock.method(backend.folders, 'claim', async () => {})
  const release = t.mock.method(backend.folders, 'release', async () => {})
  t.mock.method(backend.chat, 'models', async () => catalog)
  let created = 0
  const create = t.mock.method(backend.chat, 'create', async () => `session-${++created}`)
  const attach = t.mock.method(backend.chat, 'attach', (_params: unknown, _sinks: ChatSinks) => ({
    ready: Promise.resolve(),
    dispose() {}
  }))
  const close = t.mock.method(backend.chat, 'close', async () => {})
  const opened = t.mock.method(backend.projects, 'opened', async () => {})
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
      restoreRunes()
    }
  })
  return { resolve, claim, release, create, attach, close, opened }
}

function text(text: string): ChatPart[] {
  return [{ type: 'text', text }]
}

async function confirm(answer: boolean) {
  // Let the focus queue reach the dialog, including any destination claim.
  await setImmediate()
  const request = getPendingRequest()
  assert.equal(request?.kind, 'confirm')
  await resolvePendingConfirm(request.id, answer)
  return request.message
}

test('a background draft whose session the service retired keeps its view, text and folder', async (t) => {
  const { create, attach } = workbench(t)

  const id = await openFolder(folderPath)
  assert.ok(id)
  const controller = chats.getController(id)!
  await controller.attach()
  const text = [{ type: 'text' as const, text: 'unsent' }]
  controller.draft = text
  const stored = await openChat({ folderPath: '/other', sessionId: 'stored' })

  attach.mock.calls[0].arguments[1].onEvent({ type: 'closed', message: '', missing: true })
  // Let the replacement session finish creating and attaching.
  await setImmediate()

  assert.equal(chats.getController(id), controller)
  assert.equal(controller.draft, text)
  assert.equal(controller.folderPath, folderPath)
  assert.equal(create.mock.callCount(), 2)
  assert.equal(attach.mock.callCount(), 2)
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

test('opening a project starts a draft, and hiding chat clears when tabs close or a chat opens', async (t) => {
  const { opened } = workbench(t)
  const chat = await openChat({ folderPath, sessionId: 'stored' })
  assert.ok(chat)

  // Opening a folder with a tab and expandTabs fills the workspace until toggled back or tabs close.
  await openInFolder(
    folderPath,
    (path) => openTextTab(path, { kind: 'disk', path: `${path}/README.md` }, { temporary: false }),
    { expandTabs: true }
  )
  assert.equal(getPaneLayout(folderPath), 'tabs')
  setPaneLayout('split', folderPath)
  assert.equal(getPaneLayout(folderPath), 'split')
  setPaneLayout('tabs', folderPath)
  assert.equal(getPaneLayout(folderPath), 'tabs')

  // Switching to chat collapses the split pane; showing tabs restores split view.
  setPaneLayout('chat', folderPath)
  assert.equal(getPaneLayout(folderPath), 'chat')
  // Opening a chat while collapsed keeps tabs collapsed.
  await openChat({ folderPath, sessionId: 'stored' })
  assert.equal(getPaneLayout(folderPath), 'chat')
  setPaneLayout('split', folderPath)
  assert.equal(getPaneLayout(folderPath), 'split')

  // Clicking a chat while tabs are expanded switches to split without collapsing tabs.
  setPaneLayout('tabs', folderPath)
  await openChat({ folderPath, sessionId: 'stored' })
  assert.equal(getPaneLayout(folderPath), 'split')

  // Toggle and reveal helpers follow effective desktop transitions.
  toggleChatExpanded(folderPath)
  assert.equal(getEffectivePaneLayout(folderPath), 'chat')
  toggleChatExpanded(folderPath)
  assert.equal(getEffectivePaneLayout(folderPath), 'split')
  toggleTabsExpanded(folderPath)
  assert.equal(getEffectivePaneLayout(folderPath), 'tabs')
  revealChatPane(folderPath)
  assert.equal(getEffectivePaneLayout(folderPath), 'split')
  toggleTabsExpanded(folderPath)
  assert.equal(getEffectivePaneLayout(folderPath), 'tabs')
  toggleTabsExpanded(folderPath)
  assert.equal(getEffectivePaneLayout(folderPath), 'split')

  // Closing the last tab while tabs are expanded resets layout to chat, and empty panes stay in chat.
  setPaneLayout('tabs', folderPath)
  assert.equal(getPaneLayout(folderPath), 'tabs')
  await closeRightTabs(() => true)
  assert.equal(getPaneLayout(folderPath), 'chat')
  setPaneLayout('tabs', folderPath)
  assert.equal(getPaneLayout(folderPath), 'chat')

  // Opening a project always lands on its empty new-chat stage (never jumps into a saved chat).
  assert.equal((await openFolder('/other')) !== null, true)
  assert.equal(getActiveFolderPath(), '/other')
  assert.equal(getDraft()?.folderPath, '/other')
  assert.equal((await openFolder(folderPath)) !== null, true)
  assert.equal(getActiveFolderPath(), folderPath)
  assert.equal(getDraft()?.folderPath, folderPath)
  assert.notEqual(getSelectedItem()?.key, chat)
  assert.ok(opened.mock.calls.some((call) => (call.arguments as unknown[])[0] === '/other'))
})

test('recordProjectOpened fires once for same-folder and cross-folder openInFolder, and never for Space', async (t) => {
  const { opened } = workbench(t)
  const hadEffect = Object.getOwnPropertyDescriptor(globalThis, '$effect')
  Object.defineProperty(globalThis, '$effect', {
    configurable: true,
    value: Object.assign((fn: () => void) => fn(), { root: (fn: () => void) => (fn(), () => {}) })
  })
  t.after(() => {
    if (hadEffect) Object.defineProperty(globalThis, '$effect', hadEffect)
    else Reflect.deleteProperty(globalThis, '$effect')
  })
  t.mock.method(backend.chats, 'home', async () => '/home')
  t.mock.method(backend.folders, 'home', async () => '/home')
  const listeners = Promise.withResolvers<() => void>()
  t.mock.method(backend.machines, 'onChanged', () => listeners.promise)
  t.mock.method(backend.machines, 'onStatus', async () => () => {})
  t.mock.method(backend.settings, 'onChanged', async () => () => {})
  const stopMachines = initMachines()
  t.after(() => {
    stopMachines()
    listeners.resolve(() => {})
  })
  await setImmediate()
  assert.equal(chatsHomeLabel(null), '/home')

  // Seed an initial draft in /project, then switch to /other via openInFolder (cross-folder).
  assert.ok(await openFolder(folderPath))
  opened.mock.resetCalls()
  assert.equal(await openInFolder('/other', () => 'cross'), 'cross')
  assert.deepEqual(
    opened.mock.calls.map((call) => call.arguments[0]),
    ['/other']
  )

  // Calling openInFolder in the already active /other folder (same-folder) fires once.
  opened.mock.resetCalls()
  assert.equal(await openInFolder('/other', () => 'same'), 'same')
  assert.deepEqual(
    opened.mock.calls.map((call) => call.arguments[0]),
    ['/other']
  )

  // Space opens never record a project open, whether via openFolder or newChat().
  opened.mock.resetCalls()
  assert.ok(await openFolder('/home'))
  removeOpenItems(() => true)
  assert.ok(await newChat())
  assert.equal(opened.mock.callCount(), 0)
})

test('a chat whose folder is gone opens without a folder claim', async (t) => {
  const { claim, release } = workbench(t)
  assert.ok(await openChat({ folderPath: '/other', sessionId: 'kept' }))
  const missing = { kind: 'folderMissing', path: folderPath, message: 'Folder not found: /project' }
  claim.mock.mockImplementationOnce(async () => {
    throw missing
  })

  const id = await openChat({ folderPath, sessionId: 'stored' })

  assert.ok(id)
  assert.equal(getSelectedItem()?.key, id)
  assert.equal(getActiveFolderPath(), null)
  assert.deepEqual(
    release.mock.calls.map((call) => call.arguments[0]),
    [folderPath, '/other']
  )
  assert.deepEqual(getNotifications(), [])
})

test('eviction takes the least recent view without unsent work, and never one with it', (t) => {
  workbench(t)
  const callbacks = { onSessionId() {}, onMissing() {}, onInfo() {}, onChild() {} }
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

const source = { folderPath, sessionId: 'root', title: 'Root Chat' }
const moved = { folderPath: '/other', sessionId: 'copy', sourceOpen: null as string | null }

test('Done and Move preflight root and child work before mutation', async (t) => {
  workbench(t)
  const move = t.mock.method(backend.chats, 'moveTo', async () => moved)
  const done = t.mock.method(backend.chats, 'done', async () => {})
  const root = (await openChat(source))!
  const task = { folderPath, sessionId: 'child', rootSessionId: 'root', title: 'Task' }
  const child = (await openChat({ ...task, isChild: true }))!
  chats.getController(root)!.draft = text('unsent')
  const ask = createAskDraft(parseAskBlocks({ blocks: [{ type: 'text', id: 'name', question: 'Name?' }] })!)
  chats.getController(child)!.askDrafts.call = ask
  ask.questions.$name.text = 'edited'

  for (const action of [() => markChatDone(folderPath, 'root'), () => moveChat(source, '/other')]) {
    const result = action()
    const message = await confirm(false)
    for (const name of ['Root Chat', 'Task', 'draft', 'Ask answers']) assert.ok(message.includes(name), message)
    assert.equal(await result, false)
  }
  const stale = moveChat(source, '/other')
  ask.questions.$name.text = 'changed during confirmation'
  await confirm(true)
  assert.equal(await stale, false)
  assert.equal(move.mock.callCount(), 0)
  assert.equal(done.mock.callCount(), 0)
  assert.deepEqual(chats.getController(root)?.draft, text('unsent'))
  assert.equal(chats.getController(child)?.askDrafts.call, ask)
})

test('a move that went through opens the copy, and never discards a source that changed or stayed open', async (t) => {
  workbench(t)
  const root = (await openChat(source))!
  const controller = chats.getController(root)!
  controller.draft = text('before')
  const move = t.mock.method(backend.chats, 'moveTo', async () => moved)
  // The source is edited while the move runs; then the service could not mark it Done.
  move.mock.mockImplementationOnce(async () => {
    controller.draft = text('after')
    return moved
  }, 0)
  move.mock.mockImplementationOnce(async () => ({ ...moved, sourceOpen: 'busy' }), 1)
  for (const [attempt, title] of [/original kept open/, /original not closed/].entries()) {
    const result = moveChat(source, '/other')
    await confirm(true)
    assert.equal(await result, true)
    assert.equal(move.mock.callCount(), attempt + 1)
    assert.deepEqual(chats.getController(root)?.draft, text('after'))
    assert.match(getNotifications()[0].title, title)
    assert.equal(getSelectedItem()?.sessionId, 'copy')
    clearAllNotifications()
  }

  // Nothing in the way: the original's view closes and the copy is what shows.
  controller.draft = []
  assert.equal(await moveChat(source, '/other'), true)
  assert.equal(chats.getController(root), undefined)
  assert.deepEqual(
    getOpenItems().map((item) => item.sessionId),
    ['copy']
  )
  assert.deepEqual(getNotifications(), [])
})

test('Done cannot discard a replacement controller even with byte-identical input', async (t) => {
  workbench(t)
  const root = (await openChat(source))!
  const original = chats.getController(root)!
  original.draft = text('keep')
  t.mock.method(backend.chats, 'done', async () => {
    chats.releaseEntry(root)
    await openChat(source)
    chats.getController(root)!.draft = text('keep')
  })
  const result = markChatDone(folderPath, 'root')
  await confirm(true)
  await result
  assert.notEqual(chats.getController(root), original)
  assert.deepEqual(chats.getController(root)?.draft, text('keep'))
})

test('denied and cancelled moves keep selection, release claims and never append a destination seed', async (t) => {
  const { claim, release, close } = workbench(t)
  const parts: ChatPart[] = [...text('draft'), { type: 'file', path: 'note://old/file' }]
  const key = (await openFolder(folderPath, { seed: parts }))!
  const controller = chats.getController(key)!
  await controller.attach()
  claim.mock.mockImplementationOnce(async () => {
    throw new Error('denied')
  })
  assert.equal(await openFolder('/denied'), null)
  const seed: ChatPart[] = [{ type: 'file', path: 'note://new' }]
  const cancelled = openFolder('/other', { seed })
  assert.match(await confirm(false), /note:\/\/old\/file/)
  assert.equal(await cancelled, null)
  assert.deepEqual(
    release.mock.calls.map((call) => call.arguments[0]),
    ['/denied', '/other']
  )
  assert.equal(getActiveFolderPath(), folderPath)
  assert.equal(getSelectedItem()?.key, key)
  assert.equal(close.mock.callCount(), 0)
  assert.equal(controller.relocating, false)
  assert.deepEqual(controller.draft, parts)

  const moved = openFolder('/other', { seed })
  await confirm(true)
  assert.deepEqual(chats.getController((await moved)!)?.draft, [...text('draft'), ...seed])
  assert.equal(close.mock.callCount(), 1)
})

test('a picker result queued behind another selection cannot close or move the old draft', async (t) => {
  workbench(t)
  const key = (await openFolder(folderPath, { seed: text('unsent') }))!
  const revision = getSelectionRevision()
  const selected = openChat(moved)
  assert.equal(await openFolder('/late', { seed: [], origin: { key, revision } }), null)
  assert.equal(getSelectedItem()?.key, await selected)
  assert.equal(getDraft()?.key, key)
  assert.deepEqual(chats.getController(key)?.draft, text('unsent'))
})

test('an unavailable draft moves to local Space without waiting for or closing a late remote session', async (t) => {
  const { resolve, create, attach, close } = workbench(t)
  const key = (await openFolder('axome://remote/project', { seed: text('keep') }))!
  const creating = Promise.withResolvers<string>()
  create.mock.mockImplementationOnce(() => creating.promise)
  const pending = chats.getController(key)!.attach()
  await setImmediate()
  assert.equal(create.mock.callCount(), 1)
  resolve.mock.mockImplementationOnce(async () => {
    throw { kind: 'hostUnavailable', host: 'remote', message: 'offline' }
  })
  t.mock.method(backend.chats, 'home', async () => '/home')
  const move = newChat()
  await confirm(true)
  const local = (await move)!
  creating.resolve('late')
  await pending
  assert.equal(attach.mock.callCount(), 0)
  assert.equal(close.mock.callCount(), 0)
  assert.equal(getDraft()?.folderPath, '/home')
  assert.deepEqual(chats.getController(local)?.draft, text('keep'))
})

for (const outcome of ['accepted', 'unknown', 'refused']) {
  test(`a first send blocks relocation until journaled unless refused: ${outcome}`, async (t) => {
    const { close } = workbench(t)
    const key = (await openFolder(folderPath, { seed: text('sending') }))!
    const controller = chats.getController(key)!
    const send = Promise.withResolvers<void>()
    t.mock.method(backend.chat, 'prompt', () => send.promise)
    await controller.attach()
    const pending = controller.send()
    assert.equal(await openInFolder('/other', () => 'opened'), null)
    if (outcome === 'accepted') send.resolve()
    else send.reject(new Error(outcome === 'unknown' ? OUTCOME_UNKNOWN : 'denied'))
    await pending
    if (outcome === 'refused') {
      const moved = (await openFolder('/other'))!
      assert.deepEqual(chats.getController(moved)?.draft, text('sending'))
    } else {
      assert.equal(await openFolder('/other'), null)
      assert.equal(getDraft()?.key, key)
      assert.equal(close.mock.callCount(), 0)
    }
  })
}

test('failed focus, attach and first delivery preserve distinct plans for manual retry', async (t) => {
  const { claim, attach } = workbench(t)
  const draft = (await openFolder(folderPath, { seed: text('ordinary') }))!
  claim.mock.mockImplementationOnce(async () => {
    throw new Error('denied')
  })
  await openSeededChat('/other', text('first'), 'One')
  const [first] = getRecoverableSeeds()
  assert.equal(getSelectedItem()?.key, draft)
  const second = (await openSeededChat(folderPath, text('second'), 'Two'))!
  const controller = chats.getController(second)!
  attach.mock.mockImplementationOnce(() => ({ ready: Promise.reject(new Error('offline')), dispose() {} }))
  await assert.rejects(controller.attach(), /offline/)
  assert.ok(controller.sessionId)
  attach.mock.mockImplementation(() => {
    controller.connection = 'live'
    return { ready: Promise.resolve(), dispose() {} }
  })
  const delivery = Promise.withResolvers<void>()
  const prompt = t.mock.method(backend.chat, 'prompt', async () => {})
  prompt.mock.mockImplementationOnce(() => delivery.promise)
  assert.equal(await recoverSeed(second), second)
  await setImmediate()
  assert.equal(prompt.mock.callCount(), 1)
  assert.equal(controller.hasUnsentWork, true)
  controller.draft = text('more')
  delivery.reject(new Error('lost response'))
  await setImmediate()
  const labels = getRecoverableSeeds().map((item) => item.seedLabel)
  assert.equal(new Set(labels).size, 2)
  assert.equal(await recoverSeed(first.key), first.key)
  assert.equal(getActiveFolderPath(), '/other')
  assert.equal(await recoverSeed(second), second)
  assert.deepEqual(controller.draft, text('second\nmore'))
  await controller.send()
  assert.deepEqual(
    prompt.mock.calls.map((call) => call.arguments[3]),
    [text('second'), text('second\nmore')]
  )
  assert.equal(getDraft()?.key, draft)
  assert.deepEqual(chats.getController(draft)?.draft, text('ordinary'))
})

test('agentChat tabs retain and release registry entries outside component mount', async (t) => {
  workbench(t)
  const key = agentChatEntryKey(folderPath, 'child-1')
  assert.equal(chats.getEntry(key), undefined)

  const tabId = openAgentChatTab(folderPath, 'child-1', 'root-1', 'designer')
  const entry = chats.getEntry(key)
  assert.ok(entry, 'openAgentChatTab must retain the ChatRegistryEntry before any surface mounts')
  assert.equal(entry.controller.sessionId, 'child-1')

  // Persisted agentChat tabs restored on startup must also retain their registry entries.
  sessionStorage.setItem(
    'axome:workbench:web:session:v1',
    JSON.stringify({
      rightPanes: {
        [folderPath]: {
          tabs: [
            {
              kind: 'agentChat',
              folderPath,
              sessionId: 'child-1',
              rootSessionId: 'root-1',
              label: 'designer',
              temporary: false
            }
          ],
          activeIndex: 0,
          layout: 'split'
        }
      },
      lastChat: null
    })
  )
  chats.releaseEntry(key)
  assert.equal(chats.getEntry(key), undefined)
  restoreRightPanes()
  assert.ok(chats.getEntry(key), 'restoreRightPanes must retain entries for restored agentChat tabs')

  // Closing the tab releases and removes its registry entry.
  const tab = getRightTab(openAgentChatTab(folderPath, 'child-1', 'root-1', 'designer'))!
  assert.equal(await closeRightTab(tab, () => true), true)
  assert.equal(chats.getEntry(key), undefined)
})

test('moveChat closes source chat-scoped tabs when original closes and keeps them when original stays open', async (t) => {
  workbench(t)
  await openChat(source)
  const agentTabId = openAgentChatTab(folderPath, 'child-1', 'root', 'designer')
  const diffTabId = openDiffTab(folderPath, {
    kind: 'chat',
    sessionId: 'root',
    scope: 'session',
    label: 'Changes',
    files: []
  })
  const agentKey = agentChatEntryKey(folderPath, 'child-1')
  assert.ok(getRightTab(agentTabId))
  assert.ok(getRightTab(diffTabId))
  assert.ok(chats.getEntry(agentKey))

  const move = t.mock.method(backend.chats, 'moveTo', async () => ({ ...moved, sourceOpen: 'busy' }))
  assert.equal(await moveChat(source, '/other'), true)
  assert.ok(getRightTab(agentTabId), 'agentChat tab stays open when original remains open')
  assert.ok(getRightTab(diffTabId), 'chat diff tab stays open when original remains open')
  assert.ok(chats.getEntry(agentKey))

  move.mock.mockImplementationOnce(async () => moved)
  assert.equal(await moveChat(source, '/other'), true)
  assert.equal(getRightTab(agentTabId), undefined, 'agentChat tab closes when original closes')
  assert.equal(getRightTab(diffTabId), undefined, 'chat diff tab closes when original closes')
  assert.equal(chats.getEntry(agentKey), undefined, 'closing agentChat tab releases registry entry')
  assert.deepEqual(getRightTabs('/other'), [])
})
