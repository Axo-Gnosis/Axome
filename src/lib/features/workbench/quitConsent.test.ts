import assert from 'node:assert/strict'
import { test } from 'node:test'
import { backend } from '$lib/api/backend'
import { installPlatform, type Platform } from '$lib/platform'
import { acquireTextModel } from '$lib/features/editor/renderers/monaco/text/modelCache'
import { setTextSurfaceDirty } from './surfaces/text/buffers.svelte'
import { useRunes, useScratchStorage } from './testStorage'

using runes = { [Symbol.dispose]: useRunes() }
const { snapshotQuitConsent } = await import('./quitConsent')
const { closeRightTabs, createUntitledTextTab } = await import('./rightPane.svelte')
const { flushWorkbench } = await import('./persistence')
const { retainChat, removeOpenItems } = await import('./openItems.svelte')
const { ensureEntry } = await import('$lib/features/chat/registry')

test('quit consent checks hidden untitled edits, including changes while already dirty', async (t) => {
  const restore = useScratchStorage()
  installPlatform({ clientId: 'quit-consent', native: {} } as Platform)
  const tabId = createUntitledTextTab('/background')
  let version = 1
  const model = {
    isDisposed: () => false,
    getVersionId: () => version,
    getValueLength: () => 1,
    dispose() {}
  }
  const monaco = { editor: { createModel: () => model } } as unknown as typeof import('monaco-editor')
  const handle = acquireTextModel({ monaco, tabId, diskPath: null, value: '', language: 'plaintext' })!
  t.after(async () => {
    try {
      await closeRightTabs(() => true)
      handle.release()
      flushWorkbench()
    } finally {
      restore()
    }
  })
  const clean = snapshotQuitConsent()
  setTextSurfaceDirty(tabId, true)
  assert.equal(clean.unchanged(), false)
  const checked = snapshotQuitConsent()
  assert.match(checked.dirty[0], /^Untitled-/)
  assert.equal(checked.unchanged(), true)
  version++
  assert.equal(checked.unchanged(), false)
  const edited = snapshotQuitConsent()
  const another = createUntitledTextTab('/another')
  assert.equal(edited.unchanged(), false)
  setTextSurfaceDirty(another, true)
  assert.equal(snapshotQuitConsent().unchanged(), false, 'no verified revision for the new dirty tab')
})

test('quit checks all retained chat input and invalidates consent when an in-flight send settles', async (t) => {
  const restore = useRunes()
  t.after(() => {
    try {
      removeOpenItems(() => true)
    } finally {
      restore()
    }
  })
  const callbacks = { onSessionId() {}, onMissing() {}, onFolderMissing() {}, onInfo() {}, onChild() {} }
  const item = retainChat('/other', 'session', { title: 'Background' })
  const { controller } = ensureEntry(item, callbacks)
  const plan = retainChat('/project', null, { title: 'Plan' })
  ensureEntry(plan, callbacks).controller.offerSeed([{ type: 'text', text: 'private' }])
  const send = Promise.withResolvers<void>()
  t.mock.method(backend.chat, 'prompt', () => send.promise)
  controller.draft = [{ type: 'text', text: 'sending' }]
  const pending = controller.send()
  controller.draft = []
  const checked = snapshotQuitConsent()
  assert.deepEqual(checked.chats, ['Plan: plan message', 'Background: pending send'])
  assert.equal(checked.unchanged(), true)
  send.resolve()
  await pending
  assert.equal(checked.unchanged(), false)
})
