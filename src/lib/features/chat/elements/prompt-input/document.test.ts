import test from 'node:test'
import assert from 'node:assert/strict'
import type { ChatCommand, ChatPart } from '$lib/types/backend'
import {
  commandArguments,
  documentParts,
  documentPosition,
  documentTargets,
  documentText,
  offeredCommand,
  parseCommandLine,
  partsDocument,
  promptSchema,
  type Builtin
} from './document'

const builtin = (name: string, properties: Record<string, unknown>, required: string[] = []): ChatCommand => ({
  kind: 'builtin',
  name,
  description: '',
  policy: 'alongside',
  origin: null,
  parameters: { type: 'object', properties, required }
})
const commands: ChatCommand[] = [
  builtin('shake', { mode: { type: 'string', enum: ['elide', 'images'] } }, ['mode']),
  builtin('note', { level: { type: 'integer' }, text: { type: 'string' } }),
  builtin('navigate', { entry: { type: 'string', format: 'entry' } }),
  { kind: 'skill', name: 'greet', description: '', policy: 'queued', argumentHint: null, origin: null },
  { kind: 'registered', name: 'hello', description: '', policy: 'alongside', argumentHint: 'text', origin: null }
]
const parse = (text: string, caret = text.length) => parseCommandLine(text, caret, commands)

test('command lines are only offered built-ins followed by whitespace', () => {
  assert.equal(parse('/shake'), null)
  assert.equal(parse('/greet Alice'), null)
  assert.equal(parse('/hello alpha  "beta gamma"'), null)
  assert.equal(parse('/navigate x'), null)
  assert.equal(parse('hello /shake images'), null)
})

test('arguments fill fields in order and the caret offers the next one', () => {
  const line = parse('/shake ')!
  assert.deepEqual(line.args, [])
  assert.deepEqual(line.missing, ['mode'])
  assert.deepEqual(
    { ...line.slot, field: undefined },
    { name: 'mode', field: undefined, from: 7, to: 7, text: '', last: true }
  )
  assert.deepEqual([parse('/shake im')!.slot?.from, parse('/shake im')!.slot?.to], [7, 9])
})

test('text past the last argument is flagged', () => {
  const line = parse('/shake images and more')!
  assert.deepEqual(
    line.args.map((arg) => arg.text),
    ['images']
  )
  assert.deepEqual(line.extra, { from: 14, to: 22, text: 'and more' })
})

test('a trailing free-text field takes the rest of the line', () => {
  const line = parse('/note 3 keep  this  verbatim')!
  assert.deepEqual(
    line.args.map((arg) => arg.text),
    ['3', 'keep  this  verbatim']
  )
  assert.equal(line.extra, null)
  const values = Object.fromEntries(line.args.map((arg) => [arg.name, arg.text]))
  assert.deepEqual(commandArguments(commands[1] as Builtin, values).args, { level: 3, text: 'keep  this  verbatim' })
})

test('promptSchema preserves internal and trailing newlines across document round-trips', () => {
  assert.equal(promptSchema.nodes.paragraph.whitespace, 'pre')
  const parts = [
    { type: 'text' as const, text: 'first line\nsecond line\n\n' },
    { type: 'file' as const, path: 'src/lib/app.ts' },
    { type: 'text' as const, text: '\ntrailing line\n' }
  ]
  const doc = partsDocument(parts)
  assert.deepEqual(documentParts(doc), parts)
  assert.equal(documentText(doc), 'first line\nsecond line\n\n\ufffc\ntrailing line\n')
})

test('text offsets map to composer positions', () => {
  const draft: ChatPart[] = [
    { type: 'text', text: 'ab ' },
    { type: 'file', path: 'src/a.ts' },
    { type: 'text', text: ' c' }
  ]
  // "ab @src/a.ts c": positions 1..4 are text, the chip is 4..5, then text again.
  assert.deepEqual(
    [0, 3, 5, 12, 14].map((offset) => documentPosition(partsDocument(draft), offset)),
    [1, 4, 5, 5, 7]
  )
  // "- [ ] x": the six-character marker is one node; offsets inside it land after it.
  const checked = partsDocument([{ type: 'text', text: '- [ ] x' }], true)
  assert.deepEqual(
    [0, 3, 6, 7].map((offset) => documentPosition(checked, offset)),
    [1, 2, 2, 3]
  )
})

test('checklist markers round-trip through the document', () => {
  const chip: ChatPart = { type: 'file', path: 'src/a.ts' }
  const cases: ChatPart[][] = [
    [{ type: 'text', text: '- [ ] first\n- [x] second' }],
    [{ type: 'text', text: 'intro\n- [ ] item\n' }, chip],
    [chip, { type: 'text', text: '- [ ] after a chip stays text' }],
    [{ type: 'text', text: 'mid-line - [ ] stays text\n- [x] ' }, chip, { type: 'text', text: ' done' }]
  ]
  for (const parts of cases) assert.deepEqual(documentParts(partsDocument(parts, true)), parts)
  const checks: boolean[] = []
  partsDocument(cases[3], true).descendants((node) => {
    if (node.type.name === 'check') checks.push(node.attrs.checked)
  })
  assert.deepEqual(checks, [true])
  let after = 0
  partsDocument(cases[2], true).descendants((node) => void (node.type.name === 'check' && after++))
  assert.equal(after, 0)
})

test('hidden commands are omitted from slash autocomplete offers', () => {
  const visibleMode: ChatCommand = {
    kind: 'mode',
    name: 'plan',
    description: '',
    policy: 'alongside',
    argumentHint: null,
    origin: null
  }
  const hiddenMode: ChatCommand = {
    kind: 'mode',
    name: 'axome:background',
    description: '',
    policy: 'alongside',
    argumentHint: '[describe]',
    origin: null,
    hidden: true
  }
  assert.equal(offeredCommand(visibleMode), true)
  assert.equal(offeredCommand(hiddenMode), false)
})

test('inline target chips extract via documentTargets without leaking into documentParts', () => {
  const doc = promptSchema.node('doc', null, [
    promptSchema.node('paragraph', null, [
      promptSchema.node('target', { id: 'sess-1', label: '!crane' }),
      promptSchema.text(' check kernel version')
    ])
  ])
  assert.deepEqual(documentTargets(doc), ['sess-1'])
  assert.deepEqual(documentParts(doc), [{ type: 'text', text: ' check kernel version' }])
})
