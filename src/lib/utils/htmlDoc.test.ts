import assert from 'node:assert/strict'
import test from 'node:test'
import { escapeInlineJson, injectHeadPreamble } from './htmlDoc'

test('escapeInlineJson escapes closing tags and JS line terminators', () => {
  const out = escapeInlineJson({ html: '</script>', sep: '\u2028\u2029' })
  assert.equal(out.includes('</script>'), false)
  assert.equal(out.includes('\\u003c/script>'), true)
  assert.equal(out.includes('\\u2028\\u2029'), true)
})

test('injectHeadPreamble walks only the HTML5 prolog and ignores comments/body tags', () => {
  const commented =
    '<!-- <head>fake</head> --><!doctype html><html><head><title>Real</title></head><body>ok</body></html>'
  const out = injectHeadPreamble(commented, '<style>kit</style>')
  assert.equal(
    out,
    '<!-- <head>fake</head> --><!doctype html><html><head><style>kit</style><title>Real</title></head><body>ok</body></html>'
  )

  const bareScript = '<meta name="axome-kit"><script>const x = "<head>fake</head>"</script>'
  const wrapped = injectHeadPreamble(bareScript, '<style>kit</style>')
  assert.equal(wrapped.startsWith('<!doctype html><html><head><style>kit</style></head><body>'), true)
})
