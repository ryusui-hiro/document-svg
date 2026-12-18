// The annotation SDK from Node.js, on the same fixtures the Rust tests and
// `docsvg annotate bench` use (tests/fixtures/sdk).
const assert = require('node:assert/strict')
const { mkdtempSync, readFileSync, rmSync, writeFileSync } = require('node:fs')
const os = require('node:os')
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

// A one-page PDF filling one rectangle, written here so that the page boxes,
// /Rotate and /UserUnit are the test's own (the same builder as tests/sdk.rs).
function userUnitPdf(pageEntries, content) {
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    `<< /Type /Page /Parent 2 0 R /Contents 4 0 R ${pageEntries} >>`,
    `<< /Length ${content.length + 1} >>\nstream\n${content}\nendstream`,
  ]
  let out = '%PDF-1.6\n'
  const offsets = []
  objects.forEach((body, index) => {
    offsets.push(out.length)
    out += `${index + 1} 0 obj\n${body}\nendobj\n`
  })
  const xref = out.length
  out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`
  for (const offset of offsets) out += `${String(offset).padStart(10, '0')} 00000 n \n`
  out += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`
  return Buffer.from(out, 'latin1')
}

test('a PDF /UserUnit stays in toPage: visibleBox is raw and points round-trip', async () => {
  // #548. `unit` is the label "pt" on every PDF page; the size of one raw
  // coordinate is the scale of `toPage`, which is /UserUnit.
  const userUnitCases = [
    {
      name: 'original',
      pageEntries: '/MediaBox [0 0 8.5 11] /UserUnit 72',
      rect: [1, 2, 3, 4],
      userUnit: 72,
      rotation: 0,
      visibleBox: [0, 0, 8.5, 11],
      size: [612, 792],
      toPage: [72, 0, 0, -72, 0, 792],
    },
    {
      name: 'default-unit',
      pageEntries: '/MediaBox [0 0 612 792]',
      rect: [72, 144, 216, 288],
      userUnit: 1,
      rotation: 0,
      visibleBox: [0, 0, 612, 792],
      size: [612, 792],
      toPage: [1, 0, 0, -1, 0, 792],
    },
    {
      name: 'rotated-nonzero-origin',
      pageEntries: '/MediaBox [0 0 10 12] /CropBox [1 2 7.5 10] /Rotate 90 /UserUnit 72',
      rect: [2, 3, 3, 4],
      userUnit: 72,
      rotation: 90,
      visibleBox: [1, 2, 7.5, 10],
      size: [576, 468],
      toPage: [0, 72, 72, 0, -144, -72],
    },
    {
      name: 'rotated-270-fractional-unit',
      pageEntries: '/MediaBox [-20 -30 180 270] /CropBox [-10 -20 150 220] /Rotate 270 /UserUnit 2.5',
      rect: [20, 40, 60, 80],
      userUnit: 2.5,
      rotation: 270,
      visibleBox: [-10, -20, 150, 220],
      size: [600, 400],
      toPage: [0, -2.5, -2.5, 0, 550, 375],
    },
  ]
  const close = (actual, expected, message) =>
    assert.ok(Math.abs(actual - expected) < 1e-9, `${message}: ${actual} is not ${expected}`)
  const temporary = mkdtempSync(path.join(os.tmpdir(), 'document-svg-user-unit-'))
  try {
    for (const entry of userUnitCases) {
      const { name } = entry
      const [rx, ry, rw, rh] = entry.rect
      const file = path.join(temporary, `${name}.pdf`)
      writeFileSync(file, userUnitPdf(entry.pageEntries, `0 0 1 rg ${rx} ${ry} ${rw} ${rh} re f`))
      const indexed = await indexDocument(file, { documentId: name })
      // What another process, language or older reader receives.
      const document = JSON.parse(JSON.stringify(indexed))
      const page = document.manifest.pages[0]
      assert.deepEqual([page.width, page.height], entry.size, name)

      // The fields manifests have always had: nothing renamed or added.
      const space = page.sourceSpace
      assert.deepEqual(Object.keys(space).sort(), ['name', 'rotation', 'toPage', 'unit', 'visibleBox'], name)
      assert.equal(space.name, 'pdf-user-space', name)
      assert.equal(space.unit, 'pt', name)
      assert.equal(space.rotation, entry.rotation, name)
      assert.deepEqual(space.visibleBox, entry.visibleBox, name)
      space.toPage.forEach((value, index) => close(value, entry.toPage[index], `${name} toPage[${index}]`))
      const [a, b, c, d] = space.toPage
      close(Math.sqrt(Math.abs(a * d - b * c)), entry.userUnit, `${name} scale`)

      // The raw box through the binding is the whole page, in points.
      const [x0, y0, x1, y1] = entry.visibleBox
      const corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(([x, y]) =>
        mapPoint(document, 'page-0001', x, y, 'source', 'page-pt'),
      )
      close(Math.min(...corners.map((point) => point[0])), 0, `${name} left`)
      close(Math.min(...corners.map((point) => point[1])), 0, `${name} top`)
      close(Math.max(...corners.map((point) => point[0])), page.width, `${name} right`)
      close(Math.max(...corners.map((point) => point[1])), page.height, `${name} bottom`)

      // The filled rectangle, given in raw coordinates, is where it was drawn.
      const drawn = document.pages[0].elements.elements.find((element) => element.elementId === 'pdf-path-1-1').bbox
      const mapped = [[rx, ry], [rx + rw, ry + rh]].map(([x, y]) =>
        mapPoint(document, 'page-0001', x, y, 'source', 'page-pt'),
      )
      const error = Math.max(
        Math.abs(Math.min(mapped[0][0], mapped[1][0]) - drawn.x),
        Math.abs(Math.min(mapped[0][1], mapped[1][1]) - drawn.y),
        Math.abs(Math.max(mapped[0][0], mapped[1][0]) - (drawn.x + drawn.width)),
        Math.abs(Math.max(mapped[0][1], mapped[1][1]) - (drawn.y + drawn.height)),
      )
      assert.ok(error <= 0.5, `${name}: drawn ${error} pt away`)
      const sourceSha256 = document.manifest.sourceSha256
      const annotations = {
        schemaVersion: '1.0',
        documentId: name,
        sourceSha256,
        revision: 1,
        annotations: [
          {
            schemaVersion: '1.0',
            id: 'filled',
            target: {
              documentId: name,
              sourceSha256,
              pageId: 'page-0001',
              selectors: [{ type: 'RectSelector', space: 'source', x: rx, y: ry, width: rw, height: rh }],
            },
            body: { kind: 'label', label: 'filled' },
            origin: { type: 'manual', author: 'test' },
            review: { status: 'accepted', requiresReview: false },
            revision: 1,
            created: '2026-01-01T00:00:00Z',
          },
        ],
      }
      assert.deepEqual(validateAnnotations(annotations, document).issues, [], name)
      const [resolution] = resolveAnnotations(annotations, document)
      assert.equal(resolution.status, 'resolved', `${name}: ${JSON.stringify(resolution)}`)

      // source -> normalized -> source, and the same through page points.
      const points = [
        [x0, y0],
        [x1, y1],
        [rx, ry],
        [rx + rw, ry + rh],
        [(x0 + x1) / 2, (y0 * 3 + y1) / 4],
      ]
      for (const [x, y] of points) {
        const normalized = mapPoint(document, 'page-0001', x, y, 'source', 'normalized')
        for (const value of normalized) assert.ok(value >= -1e-9 && value <= 1 + 1e-9, `${name}: ${value}`)
        const again = mapPoint(document, 'page-0001', normalized[0], normalized[1], 'normalized', 'source')
        close(again[0], x, `${name} x through normalized`)
        close(again[1], y, `${name} y through normalized`)
        const inPoints = mapPoint(document, 'page-0001', x, y, 'source', 'page-pt')
        close(inPoints[0], normalized[0] * page.width, `${name} x in points`)
        close(inPoints[1], normalized[1] * page.height, `${name} y in points`)
        const back = mapPoint(document, 'page-0001', inPoints[0], inPoints[1], 'page-pt', 'source')
        close(back[0], x, `${name} x through points`)
        close(back[1], y, `${name} y through points`)
      }
    }
  } finally {
    rmSync(temporary, { recursive: true, force: true })
  }
})
