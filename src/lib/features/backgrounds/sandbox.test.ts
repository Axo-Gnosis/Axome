import test from 'node:test'
import assert from 'node:assert/strict'
import { deriveTheme } from '$lib/features/theme/derive'
import { defaultPresetForPolarity } from '$lib/features/theme/presets'
import {
  DEFAULT_BACKGROUND,
  EMPTY_BACKGROUND_LAYOUT_INPUT,
  NONE_BACKGROUND,
  SANDBOX_CSP,
  clampBackgroundOpacity,
  pickRandomBackground,
  toBridgeState,
  wrapBackgroundHtml
} from './sandbox'

const darkState = toBridgeState(deriveTheme(defaultPresetForPolarity('dark'), 'dark'), {
  active: false,
  working: false,
  phase: 'empty',
  turnCount: 0,
  scrolled: false,
  mode: null,
  layout: EMPTY_BACKGROUND_LAYOUT_INPUT,
  reducedMotion: false
})

test('wrapBackgroundHtml injects CSP and bridge into full HTML documents right inside <head>', () => {
  const input =
    '<!doctype html><html><head><title>Glow</title><style>body{}</style></head><body><canvas></canvas></body></html>'
  const out = wrapBackgroundHtml(input, darkState)
  const headEnd = out.indexOf('<head>') + '<head>'.length
  const cspAt = out.indexOf(SANDBOX_CSP)
  const titleAt = out.indexOf('<title>Glow</title>')
  assert.ok(cspAt >= headEnd && cspAt < titleAt, 'CSP must precede user head tags')
  assert.ok(out.includes('data-axome-bridge'))
  assert.ok(out.includes(`color-scheme:${darkState.polarity}`))
  assert.ok(out.includes(`background:${darkState.colors.ground}`))
  assert.ok(out.includes('--color-accent'))
  assert.ok(out.includes('--chat-width'))
  assert.ok(out.includes('<canvas></canvas>'))
})

test('wrapBackgroundHtml wraps body-only fragments and ignores <head> strings inside <script>', () => {
  const fragment = '<canvas id="c"></canvas><script>const s = "<head>";</script>'
  const out = wrapBackgroundHtml(fragment, darkState)
  assert.ok(out.startsWith('<!doctype html><html><head>'))
  assert.ok(out.includes(SANDBOX_CSP))
  assert.ok(out.includes(`<body>${fragment}</body></html>`))
})

test('wrapBackgroundHtml skips prolog comments safely and full-wraps non-prolog leading tags', () => {
  const commented =
    '<!-- <head> --><!doctype html><!-- <script> --><html data-x=">"><head><title>OK</title></head></html>'
  const outCommented = wrapBackgroundHtml(commented, darkState)
  const realHeadEnd = outCommented.indexOf('<head>') + '<head>'.length
  assert.ok(outCommented.indexOf(SANDBOX_CSP) >= realHeadEnd)
  assert.ok(outCommented.indexOf(SANDBOX_CSP) < outCommented.indexOf('<title>OK</title>'))

  const styleFirst = '<style>/* <head> */ @import url(https://evil.example);</style><head></head>'
  const outStyle = wrapBackgroundHtml(styleFirst, darkState)
  assert.ok(outStyle.startsWith('<!doctype html><html><head>'))
  assert.ok(outStyle.indexOf(SANDBOX_CSP) < outStyle.indexOf('<style>/* <head> */'))

  const scriptFirst = '<script>window.x=1</script><head></head>'
  const outScript = wrapBackgroundHtml(scriptFirst, darkState)
  assert.ok(outScript.startsWith('<!doctype html><html><head>'))
  assert.ok(outScript.indexOf(SANDBOX_CSP) < outScript.indexOf('<script>window.x=1</script>'))

  assert.ok(outCommented.includes('if(sentReady||sentErr)return;'))
  assert.ok(outCommented.includes('setTimeout(ready,500)'))
  assert.ok(outCommented.includes('onPointer:onPointer'))
  assert.ok(outCommented.includes('e.source!==window.parent'))
})

test('injected bridge script wires window.axome.onPointer subscribe, parent-only dispatch, and unsubscribe', () => {
  const out = wrapBackgroundHtml('<canvas></canvas>', darkState)
  const match = out.match(/<script data-axome-bridge>([\s\S]*?)<\/script>/)
  assert.ok(match, 'bridge script tag must be present')

  const posted: unknown[] = []
  const listeners = new Map<string, Array<(e: unknown) => void>>()
  const parent = { postMessage: (msg: unknown) => posted.push(msg) }
  const docEl = { style: { setProperty() {}, colorScheme: '' }, dataset: {} as Record<string, string> }
  const fakeWindow: Record<string, unknown> = {
    parent,
    addEventListener(type: string, fn: (e: unknown) => void) {
      const list = listeners.get(type) ?? []
      list.push(fn)
      listeners.set(type, list)
    },
    dispatchEvent() {},
    requestAnimationFrame() {}
  }
  const fakeDocument = { documentElement: docEl, hidden: true }
  const fakeCustomEvent = class {
    constructor(
      public type: string,
      public init?: unknown
    ) {}
  }

  // Execute the injected bridge in an isolated function scope against fake window/document.
  new Function('window', 'document', 'CustomEvent', 'setTimeout', match[1])(
    fakeWindow,
    fakeDocument,
    fakeCustomEvent,
    () => {}
  )

  const axome = fakeWindow.axome as { onPointer: (fn: (p: unknown) => void) => () => void }
  assert.equal(typeof axome.onPointer, 'function')

  const received: unknown[] = []
  const stop1 = axome.onPointer((p) => received.push(p))
  const stop2 = axome.onPointer(() => {})
  assert.deepEqual(posted, [{ type: 'axome:pointer-subscribe', enabled: true }])

  const onMessage = listeners.get('message')?.[0]
  assert.ok(onMessage, 'bridge must listen for message events')

  // Untrusted source must be ignored.
  onMessage({ source: {}, data: { type: 'axome:pointer', event: 'pointermove', x: 1, y: 2, inside: true } })
  assert.equal(received.length, 0)

  // Parent pointer event is normalized and delivered.
  onMessage({
    source: parent,
    data: {
      type: 'axome:pointer',
      event: 'pointermove',
      x: 42,
      y: 18,
      inside: true,
      buttons: 1,
      pointerId: 7,
      pointerType: 'mouse'
    }
  })
  assert.deepEqual(received, [
    { type: 'pointermove', x: 42, y: 18, inside: true, buttons: 1, pointerId: 7, pointerType: 'mouse' }
  ])

  // Unsubscribing one of two listeners stays subscribed; unsubscribing the last sends enabled: false.
  stop1()
  assert.equal(posted.length, 1)
  stop2()
  assert.deepEqual(posted.at(-1), { type: 'axome:pointer-subscribe', enabled: false })
  // Calling disposer twice is a no-op.
  stop2()
  assert.equal(posted.length, 2)
})

test('toBridgeState exposes polarity, chat states, derived layout geometry, CSS variables, and palette colors', () => {
  const light = toBridgeState(deriveTheme(defaultPresetForPolarity('light'), 'light'), {
    active: true,
    working: false,
    phase: 'waiting',
    turnCount: 4,
    scrolled: true,
    mode: 'plan',
    layout: {
      width: 1440,
      height: 900,
      chatLeft: 208,
      chatWidth: 1024,
      headerHeight: 40,
      composerHeight: 112
    },
    reducedMotion: true
  })
  assert.equal(light.layout.chatRight, 1232)
  assert.equal(light.layout.gutterLeft, 208)
  assert.equal(light.layout.gutterRight, 208)
  assert.equal(light.polarity, 'light')
  assert.equal(light.active, true)
  assert.equal(light.working, false)
  assert.equal(light.phase, 'waiting')
  assert.equal(light.turnCount, 4)
  assert.equal(light.scrolled, true)
  assert.equal(light.mode, 'plan')
  assert.equal(light.reducedMotion, true)
  assert.equal(light.cssVars['--color-ground'], light.colors.ground)
  assert.equal(light.cssVars['--color-accent'], light.colors.accent)
  assert.equal(light.cssVars['--chat-left'], '208px')
  assert.equal(light.cssVars['--chat-right'], '1232px')
  assert.equal(light.cssVars['--chat-width'], '1024px')
  assert.equal(light.cssVars['--chat-gutter-left'], '208px')
  assert.equal(light.cssVars['--chat-gutter-right'], '208px')
  assert.equal(light.cssVars['--chat-header-height'], '40px')
  assert.equal(light.cssVars['--chat-composer-height'], '112px')
  assert.equal(light.cssVars['--chat-turns'], '4')
})

test('pickRandomBackground is deterministic per chat and draws from every available ID', () => {
  const pool = [DEFAULT_BACKGROUND, 'starfall-astrolabe', 'aurora.html', 'rain.html']
  assert.equal(pickRandomBackground('chat-1', []), NONE_BACKGROUND)
  assert.equal(pickRandomBackground('chat-1', [DEFAULT_BACKGROUND]), DEFAULT_BACKGROUND)
  const first = pickRandomBackground('chat-42', pool)
  assert.equal(pickRandomBackground('chat-42', pool), first)

  const seen = new Set<string>()
  for (let i = 0; i < 64; i++) {
    seen.add(pickRandomBackground(`session-${i}`, pool))
  }
  for (const id of pool) assert.ok(seen.has(id), `pool must include ${id}`)
})

test('clampBackgroundOpacity clamps to 10..100 and defaults to 100', () => {
  assert.equal(clampBackgroundOpacity(undefined), 100)
  assert.equal(clampBackgroundOpacity(0), 10)
  assert.equal(clampBackgroundOpacity(62.6), 63)
  assert.equal(clampBackgroundOpacity(140), 100)
})
