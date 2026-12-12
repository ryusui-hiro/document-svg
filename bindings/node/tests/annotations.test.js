// The annotation SDK from Node.js, on the same fixtures the Rust tests and
// `docsvg annotate bench` use (tests/fixtures/sdk).
const assert = require('node:assert/strict')
const { readFileSync } = require('node:fs')
const path = require('node:path')
const test = require('node:test')

const {
  exportAnnotations,
  hitTest,
  indexDocument,
  mapPoint,
  mergeAnnotationCandidates,
  reanchorAnnotations,
  renderAnnotationOverlay,
  resolveAnnotations,
  validateAnnotations,
} = require('../index.js')

const fixtures = path.join(__dirname, '..', '..', '..', 'tests', 'fixtures', 'sdk')
const cases = JSON.parse(readFileSync(path.join(fixtures, 'cases.json'), 'utf8'))
const sidecar = (name) => JSON.parse(readFileSync(path.join(fixtures, 'annotations', name), 'utf8'))

async function indexFixture(name, options = {}) {
  const document = cases.documents.find((entry) => entry.name === name)
  return indexDocument(path.join(fixtures, document.file), { documentId: document.documentId, ...options })
}

test('indexDocument describes pages, matrices and elements', async () => {
  const document = await indexFixture('rotated-cropped')
  const page = document.manifest.pages[0]
  assert.equal(document.manifest.schemaVersion, '1.0')
  assert.equal(page.pageId, 'page-0001')
  assert.equal(page.width, 720)
  assert.equal(page.sourceSpace.rotation, 90)
  const element = document.pages[0].elements.elements.find((entry) => entry.elementId === 'pdf-path-1-1')
  assert.deepEqual(element.bbox, { x: 564, y: 64, width: 40, height: 120 })
  assert.equal(document.pages[0].svg, undefined)
})

test('fixture annotations resolve as the cases expect', async () => {
  for (const testCase of cases.resolve) {
    const document = await indexFixture(testCase.document)
    const annotations = sidecar(path.basename(testCase.sidecar))
    // Validation flags only what is meant to fail: an element id that is not there.
    const report = validateAnnotations(annotations, document)
    for (const issue of report.issues.filter((entry) => entry.severity === 'error')) {
      assert.equal(testCase.expected[issue.annotationId], 'orphaned', JSON.stringify(issue))
    }
    const resolutions = resolveAnnotations(annotations, document)
    for (const [id, expected] of Object.entries(testCase.expected)) {
      const resolution = resolutions.find((entry) => entry.annotationId === id)
      assert.equal(resolution.status, expected, `${testCase.sidecar} ${id}`)
    }
  }
})

test('source-space ground truth lands within half a point', async () => {
  for (const truth of cases.groundTruth) {
    const document = await indexFixture(truth.document)
    const [x0, y0, x1, y1] = truth.sourceBox
    const corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(([x, y]) =>
      mapPoint(document, 'page-0001', x, y, 'source', 'page-pt'),
    )
    const xs = corners.map((point) => point[0])
    const ys = corners.map((point) => point[1])
    const drawn = document.pages[0].elements.elements.find((entry) => entry.elementId === truth.elementId).bbox
    const error = Math.max(
      Math.abs(Math.min(...xs) - drawn.x),
      Math.abs(Math.min(...ys) - drawn.y),
      Math.abs(Math.max(...xs) - (drawn.x + drawn.width)),
      Math.abs(Math.max(...ys) - (drawn.y + drawn.height)),
    )
    assert.ok(error <= cases.tolerancePt, `${truth.document} ${truth.elementId}: ${error}`)
  }
})

test('hitTest takes pixel coordinates with zoom and device pixel ratio', async () => {
  const document = await indexFixture('rotated-cropped')
  const viewport = { width: 1440, height: 1080, devicePixelRatio: 2 }
  const [x, y] = mapPoint(document, 'page-0001', 166, 316, 'page-pt', 'pixel', { viewport })
  assert.deepEqual([x, y], [664, 1264])
  const result = hitTest(document, 'page-0001', x, y, { space: 'pixel', viewport })
  assert.equal(result.hits[0].elementId, 'pdf-text-1-6')
})

test('re-anchoring says resolved, orphaned or ambiguous', async () => {
  for (const testCase of cases.reanchor) {
    const before = await indexFixture(testCase.from)
    const after = await indexFixture(testCase.to)
    const results = reanchorAnnotations(sidecar(path.basename(testCase.sidecar)), before, after)
    for (const [id, expected] of Object.entries(testCase.expected)) {
      assert.equal(results.find((entry) => entry.annotationId === id).status, expected, `${testCase.sidecar} ${id}`)
    }
  }
})

test('overlays escape labels and exports report what they lose', async () => {
  const document = await indexFixture('report-v1', { includeSvg: true })
  const annotations = sidecar('report-v1.json')
  annotations.annotations[0].body.label = '<script>alert(1)</script>'
  const overlay = renderAnnotationOverlay(document, 'page-0001', annotations)
  assert.ok(!overlay.includes('<script'))
  assert.ok(overlay.includes('docsvg-annotations'))
  const composed = renderAnnotationOverlay(document, 'page-0001', annotations, { compose: true })
  assert.ok(composed.includes('data:image/svg+xml;base64,'))
  const w3c = exportAnnotations(annotations, document, 'w3c')
  assert.equal(JSON.parse(w3c.content).type, 'AnnotationCollection')
  assert.ok(w3c.warnings.length > 0)
  const yolo = exportAnnotations(annotations, document, 'yolo')
  assert.ok(yolo.files['page-0001.txt'].trim().split('\n').length === 5)
  assert.throws(() => exportAnnotations(annotations, document, 'pdf'), /format is one of/)
})

test('merging proposals keeps what a person made and checks the revision', () => {
  const annotations = sidecar('report-v1.json')
  const proposal = structuredClone(annotations.annotations[1])
  proposal.origin = { type: 'ai', provider: 'fixture', model: 'fixture-model', runId: 'run-2' }
  proposal.body.label = 'something else'
  proposal.review = { status: 'needs_review', requiresReview: true }
  const { annotations: merged, report } = mergeAnnotationCandidates(annotations, [proposal], annotations.revision)
  assert.deepEqual(report.kept, ['pump'])
  assert.equal(merged.annotations.find((entry) => entry.id === 'pump').body.label, 'finding')
  assert.throws(() => mergeAnnotationCandidates(merged, [], annotations.revision), /revision/)
})
