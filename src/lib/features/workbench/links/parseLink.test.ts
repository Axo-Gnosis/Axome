import assert from 'node:assert/strict'
import test from 'node:test'
import { isLocalhostUrl } from './parseLink'

test('isLocalhostUrl matches http/https loopback hosts and rejects external URLs', () => {
  assert.equal(isLocalhostUrl('http://localhost:5173/app'), true)
  assert.equal(isLocalhostUrl('https://LOCALHOST:3000'), true)
  assert.equal(isLocalhostUrl('http://127.0.0.1:8080/api'), true)
  assert.equal(isLocalhostUrl('http://[::1]:5173/'), true)
  assert.equal(isLocalhostUrl('https://example.com'), false)
  assert.equal(isLocalhostUrl('http://localhost.evil.com'), false)
  assert.equal(isLocalhostUrl('ftp://localhost:21'), false)
  assert.equal(isLocalhostUrl('local://demo.html'), false)
})
