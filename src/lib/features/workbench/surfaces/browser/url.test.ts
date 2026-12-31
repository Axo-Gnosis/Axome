import assert from 'node:assert/strict'
import test from 'node:test'
import { formatBrowserDisplayUrl, normalizeBrowserUrl, resolveAddressBarInput } from './url'

test('normalizeBrowserUrl handles loopback hosts with ports, host:port, and paths', () => {
  assert.equal(normalizeBrowserUrl('localhost:5173'), 'http://localhost:5173')
  assert.equal(normalizeBrowserUrl('localhost:5173/app?a=1'), 'http://localhost:5173/app?a=1')
  assert.equal(normalizeBrowserUrl('127.0.0.1:3000'), 'http://127.0.0.1:3000')
  assert.equal(normalizeBrowserUrl('[::1]:8080/test'), 'http://[::1]:8080/test')
  assert.equal(normalizeBrowserUrl('app.local:3000/dashboard'), 'https://app.local:3000/dashboard')
  assert.equal(normalizeBrowserUrl('example.com'), 'https://example.com')
  assert.equal(normalizeBrowserUrl('https://svelte.dev/docs'), 'https://svelte.dev/docs')
  assert.equal(normalizeBrowserUrl('/tmp/demo file.html'), 'file:///tmp/demo%20file.html')
  assert.equal(normalizeBrowserUrl('mockup.html', '/repo/app'), 'file:///repo/app/mockup.html')
  assert.equal(normalizeBrowserUrl('about:blank'), 'about:blank')
  assert.equal(normalizeBrowserUrl(''), 'about:blank')
})

test('resolveAddressBarInput preserves local:// round-trips and sibling session files', () => {
  const realUrl = 'file:///home/u/.local/share/axome/axo/sessions/--repo--/2026-01-01_abc/local/mockup.html'
  assert.equal(formatBrowserDisplayUrl(realUrl), 'local://mockup.html')

  // Pressing Enter on the displayed `local://mockup.html` keeps the real `file://` URL.
  const same = resolveAddressBarInput('local://mockup.html', realUrl, 'local://mockup.html')
  assert.equal(same.url, realUrl)
  assert.equal(same.displayUrl, 'local://mockup.html')

  // Editing to a sibling `local://other.html` resolves inside the same session `local/` root.
  const sibling = resolveAddressBarInput('local://sub/other.html?v=2', realUrl, 'local://mockup.html')
  assert.equal(
    sibling.url,
    'file:///home/u/.local/share/axome/axo/sessions/--repo--/2026-01-01_abc/local/sub/other.html?v=2'
  )
  assert.equal(sibling.displayUrl, 'local://sub/other.html?v=2')

  // Navigating away to an HTTP URL clears `displayUrl`.
  const web = resolveAddressBarInput('localhost:5173', realUrl, 'local://mockup.html')
  assert.equal(web.url, 'http://localhost:5173')
  assert.equal(web.displayUrl, null)
})
