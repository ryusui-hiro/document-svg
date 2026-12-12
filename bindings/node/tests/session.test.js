// Annotation sessions from Node.js, on the same fixtures as the Rust tests
// (tests/fixtures/sdk-session, written by scripts/generate-session-fixtures.py).
const assert = require('node:assert/strict')
const { readFileSync } = require('node:fs')
const path = require('node:path')
const test = require('node:test')

const {
  applySessionCommand,
  indexDocument,
  openSession,
  reopenSession,
  replaySession,
  sessionIdentity,
  validateSession,
} = require('../index.js')

const fixtures = path.join(__dirname, '..', '..', '..', 'tests', 'fixtures', 'sdk-session')
const read = (name) => JSON.parse(readFileSync(path.join(fixtures, name), 'utf8'))
const cases = read('cases.json')
const codeOf = (outcome) => (outcome.status === 'rejected' ? outcome.rejection.code : outcome.status)
const openCase = (scenario) => {
  const options = { ...scenario.open }
  if (options.annotations) options.annotations = read(options.annotations)
  return openSession(read(scenario.document), options)
}

test('display revisions match the fixtures and tell the layouts apart', () => {
  const a = sessionIdentity(read('documents/layout-a.json'))
  const b = sessionIdentity(read('documents/layout-b.json'))
  assert.equal(a.displayRevision, cases.displayRevisions['layout-a'])
  assert.equal(b.displayRevision, cases.displayRevisions['layout-b'])
  assert.equal(a.sourceSha256, b.sourceSha256)
  assert.equal(a.renditionId, b.renditionId)
  assert.deepEqual(a.converter, b.converter)
})

test('every scenario gives the outcomes and session the Rust reducer gives', () => {
  for (const [name, scenario] of Object.entries(cases.scenarios)) {
    const document = read(scenario.document)
    const { session, outcomes } = replaySession(openCase(scenario), read(scenario.commands), document)
    for (const [request, expected] of Object.entries(scenario.expected)) {
      const codes = outcomes.filter((outcome) => outcome.requestId === request).map(codeOf)
      assert.deepEqual(codes, [expected].flat(), `${name} ${request}`)
    }
    assert.deepEqual(session, read(scenario.session), name)
    assert.equal(validateSession(session, 'session', document).valid, true, name)
  }
})

test('one command at a time leaves the input alone and resends are duplicates', () => {
  const scenario = cases.scenarios.review
  const document = read(scenario.document)
  const opened = openCase(scenario)
  const before = JSON.stringify(opened)
  let session = opened
  const commands = read(scenario.commands)
  for (const command of commands.slice(0, 6)) {
    session = applySessionCommand(session, command, document).session
  }
  assert.equal(JSON.stringify(opened), before)
  const resent = applySessionCommand(session, commands[5], document)
  assert.equal(resent.outcome.status, 'duplicate')
  assert.deepEqual(resent.session, session)
  const malformed = applySessionCommand(session, { requestId: 'x' })
  assert.equal(malformed.outcome.rejection.code, 'invalid_command')
})

test('a new layout lists what to specify again and the old one keeps its decisions', () => {
  const change = cases.layoutChange
  const onB = reopenSession(read(change.reopenOnB.from), read(change.reopenOnB.document), change.reopenOnB.options)
  for (const [key, value] of Object.entries(change.reopenOnB.report)) {
    assert.deepEqual(onB.report[key], value, key)
  }
  assert.deepEqual(onB.session, read(change.reopenOnB.expected))
  assert.deepEqual(onB.report.currentDecisions, [])
  const after = replaySession(onB.session, change.commandsOnB.commands, read(change.commandsOnB.document))
  for (const [request, expected] of Object.entries(change.commandsOnB.expected)) {
    assert.deepEqual(after.outcomes.filter((outcome) => outcome.requestId === request).map(codeOf), [expected].flat(), request)
  }
  assert.deepEqual(after.session, read(change.commandsOnB.final))
  const backOnA = reopenSession(read(change.reopenOnA.from), read(change.reopenOnA.document), change.reopenOnA.options)
  const same = read(change.reopenOnA.sameAnnotationsAs)
  assert.deepEqual(backOnA.session.annotations, same.annotations)
  assert.deepEqual(backOnA.session.decisions, same.decisions)
  assert.deepEqual(backOnA.report.needsRespecify, [])
})

test('the session reports what Node.js can do beside it', () => {
  const session = openSession(read('documents/layout-a.json'), { sessionId: 'n', permissions: { level: 'read-only' } })
  assert.equal(session.capabilities.runtime, 'node')
  for (const [operation, status] of Object.entries(cases.capabilities.node)) {
    assert.equal(session.capabilities.operations[operation], status, operation)
  }
})

test('a session on an indexed PDF selects through a turned, zoomed view', async () => {
  const pdf = path.join(__dirname, '..', '..', '..', 'tests', 'fixtures', 'sdk', 'documents', 'rotated-cropped.pdf')
  const document = await indexDocument(pdf, { documentId: 'fixture-rotated' })
  const page = document.manifest.pages[0]
  let session = openSession(document, { sessionId: 'pdf', permissions: { level: 'select-only' } })
  // Page shown turned 90 degrees clockwise at 100 % on a 1x screen: the
  // page's point (x, y) is drawn at (height - y, x).
  const element = document.pages[0].elements.elements.find((entry) => entry.elementId === 'pdf-path-1-1')
  const { x, y, width, height } = element.bbox
  const toView = ([px, py]) => [page.height - py, px]
  const result = applySessionCommand(
    session,
    {
      schemaVersion: '1.0',
      requestId: 's-1',
      sessionId: 'pdf',
      documentId: 'fixture-rotated',
      type: 'select',
      pageId: page.pageId,
      region: {
        points: [toView([x - 1, y - 1]), toView([x + width + 1, y + height + 1])],
        view: { pageId: page.pageId, viewport: { width: page.height, height: page.width, devicePixelRatio: 1 }, rotation: 90 },
      },
    },
    document,
  )
  assert.equal(result.outcome.status, 'applied', JSON.stringify(result.outcome))
  session = result.session
  assert.deepEqual(session.selection.check.elementIds, ['pdf-path-1-1'])
  assert.equal(session.selection.selectors[0].space, 'page-pt')
})
