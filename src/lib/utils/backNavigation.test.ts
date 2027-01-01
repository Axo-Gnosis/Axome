import assert from 'node:assert/strict'
import test from 'node:test'
import { registerModal } from './modalRegistry.svelte'
import { loadRuneModule } from './runeModule'
import type * as BackNav from './backNavigation.svelte'

const backNav = await loadRuneModule<typeof BackNav>(import.meta, './backNavigation.svelte.ts')

test('handleBackStep dismisses layers in popover -> subview -> top transient modal -> pane order', () => {
  const closed: string[] = []
  let popoverOpen = true
  let subviewOpen = true
  let modalAOpen = true
  let modalBOpen = true
  let paneOpen = true

  const cleanups = [
    backNav.registerBackHandler({
      priority: 'pane',
      isActive: () => paneOpen,
      onBack: () => {
        paneOpen = false
        closed.push('pane')
      }
    }),
    registerModal({
      isOpen: () => modalAOpen,
      close: () => {
        modalAOpen = false
        closed.push('modalA')
      }
    }),
    registerModal({
      isOpen: () => modalBOpen,
      close: () => {
        modalBOpen = false
        closed.push('modalB')
      }
    }),
    backNav.registerBackHandler({
      priority: 'subview',
      isActive: () => subviewOpen,
      onBack: () => {
        subviewOpen = false
        closed.push('subview')
      }
    }),
    backNav.registerBackHandler({
      priority: 'popover',
      isActive: () => popoverOpen,
      onBack: () => {
        popoverOpen = false
        closed.push('popover')
      }
    })
  ]

  try {
    assert.equal(backNav.hasActiveBackLayer(), true)
    assert.equal(backNav.handleBackStep(), true)
    assert.equal(backNav.handleBackStep(), true)
    assert.equal(backNav.handleBackStep(), true)
    assert.equal(backNav.handleBackStep(), true)
    assert.equal(backNav.handleBackStep(), true)
    assert.equal(backNav.handleBackStep(), false)
    assert.equal(backNav.hasActiveBackLayer(), false)
    assert.deepEqual(closed, ['popover', 'subview', 'modalB', 'modalA', 'pane'])
  } finally {
    for (const off of cleanups) off()
  }
})

test('createBackSentinel cleans up when disabled without stranding ignoringPops across re-enable', () => {
  let pushes = 0
  let backs = 0
  let steps = 0

  const sentinel = backNav.createBackSentinel({
    push: () => {
      pushes += 1
    },
    back: () => {
      backs += 1
    },
    onStep: () => {
      steps += 1
    }
  })

  // Opening a layer pushes one sentinel.
  sentinel.sync(true, true)
  assert.equal(pushes, 1)
  assert.equal(backs, 0)
  assert.equal(sentinel.needsListener, false)

  // Disabling back navigation pops the sentinel and keeps the listener active until popstate lands.
  sentinel.sync(false, false)
  assert.equal(backs, 1)
  assert.equal(sentinel.needsListener, true)

  // Programmatic popstate clears the pending pop without firing onStep.
  sentinel.onPopState()
  assert.equal(steps, 0)
  assert.equal(sentinel.needsListener, false)

  // Re-enabling with an active layer pushes a fresh sentinel and handles the next real Back swipe.
  sentinel.sync(true, true)
  assert.equal(pushes, 2)
  sentinel.onPopState()
  assert.equal(steps, 1)
})
