// Capabilities, in-memory conversion, SVG checks and prompt pages, checked
// against the shared contract in tests/fixtures/sdk-capabilities.
const assert = require('node:assert/strict')
const { mkdtemp, readFile, rm, writeFile } = require('node:fs/promises')
const os = require('node:os')
const path = require('node:path')
const test = require('node:test')

const sdk = require('../index.js')
const {
  capabilities,
  checkSvg,
  convertBytes,
  errorCode,
  normalizeKeys,
  preview,
  prompt,
  renderSvg,
  svgSimilarity,
} = sdk

const repository = path.resolve(__dirname, '..', '..', '..')
const contract = require(path.join(repository, 'tests', 'fixtures', 'sdk-capabilities', 'contract.json'))
const samplePdf = path.join(repository, 'tests', 'fixtures', 'sample_browser.pdf')

const LABEL =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40" width="100" height="40">' +
  '<rect id="box" x="2" y="2" width="40" height="20" fill="#eee"/>' +
  '<text id="label" x="4" y="16" font-size="10">A label that is too long</text></svg>'

async function temporaryFolder() {
  return mkdtemp(path.join(os.tmpdir(), 'document-svg-sdk-'))
}

test('capabilities follow the shared contract with camelCase keys', () => {
  const table = capabilities()
  assert.equal(table.schema, contract.capabilities.schema)
  assert.equal(table.schemaVersion, contract.capabilities.schema_version)
  assert.equal(table.runtime, 'node')
  assert.equal(table.package.name, 'document-svg')
  assert.equal(table.package.version, require('../package.json').version)
  assert.equal(table.core.version, table.package.version)
  assert.ok(table.core.buildRevision.length > 0)
  assert.deepEqual(table.operations.map((operation) => operation.id), contract.operations)
  assert.deepEqual(table.errorCodes.map((code) => code.code), contract.error_codes.map((code) => code.code))
  for (const operation of table.operations) {
    assert.ok(contract.support_levels.includes(operation.status), operation.id)
    if (operation.status === 'unsupported') {
      assert.equal(operation.access, 'none', operation.id)
      assert.ok(operation.reason, operation.id)
    } else {
      assert.equal(operation.access, 'direct', operation.id)
      assert.equal(typeof sdk[operation.entryPoint.split(/[ (]/)[0]], 'function', operation.id)
    }
  }
  // Media and the library are reached through the command, not this package.
  for (const id of ['media', 'library']) {
    const operation = table.operations.find((item) => item.id === id)
    assert.equal(operation.status, 'unsupported')
    assert.ok(operation.alternatives.includes('cli'))
  }
  const bytes = table.inputFormats.filter((format) => format.routes.bytes === 'supported')
  assert.deepEqual(
    bytes.map((format) => [format.id, format.extensions]),
    contract.bytes_formats.map((format) => [format.source_format, format.extensions]),
  )
  assert.ok(table.inputFormats.length > 100)
  assert.equal(table.unlistedInputFormats, 'unsupported')
  for (const format of table.inputFormats) {
    assert.notEqual(format.textPositions, 'supported', format.id)
    assert.notEqual(format.semanticInfo, 'supported', format.id)
  }
  const pptx = table.outputFormats.find((format) => format.id === 'pptx')
  assert.equal(pptx.outputAsImage, 'supported')
  assert.equal(pptx.outputAsEditableShapes, 'optional')
})

test('the browser sourceFormat type lists exactly the formats read from memory', async () => {
  const types = await readFile(path.join(repository, 'bindings', 'wasm', 'web', 'index.d.ts'), 'utf8')
  const declared = types.match(/export type BrowserSourceFormat =([^\n]+)/)
  assert.ok(declared, 'BrowserSourceFormat is declared')
  const names = [...declared[1].matchAll(/'([^']+)'/g)].map((match) => match[1])
  assert.deepEqual(names, contract.bytes_formats.map((format) => format.source_format))
  const nodeTypes = await readFile(path.join(__dirname, '..', 'index.d.ts'), 'utf8')
  assert.match(nodeTypes, /sourceFormat: 'pdf' \| 'docx' \| 'xlsx' \| 'pptx' \| 'flat-opc'/)
})

test('error codes come from the message prefix', () => {
  for (const code of contract.error_codes) {
    if (code.message_prefix) assert.equal(errorCode(`${code.message_prefix}detail`), code.code)
  }
  assert.equal(errorCode('something else'), 'internal')
})

test('normalizeKeys converts between camelCase and the canonical snake_case', () => {
  const canonical = { schema_version: '1.0', input_formats: [{ text_positions: 'approximate', id: 'pdf' }] }
  const camel = normalizeKeys(canonical, 'camel')
  assert.deepEqual(camel, { schemaVersion: '1.0', inputFormats: [{ textPositions: 'approximate', id: 'pdf' }] })
  assert.deepEqual(normalizeKeys(camel, 'snake'), canonical)
  for (const [snake, expected] of Object.entries(contract.naming.examples)) {
    assert.deepEqual(Object.keys(normalizeKeys({ [snake]: 1 }, 'camel')), [expected])
  }
  assert.throws(() => normalizeKeys({}, 'kebab'), /camel/)
})

test('convertBytes converts a PDF from memory with opt-in text geometry', async () => {
  const bytes = await readFile(samplePdf)
  const plain = await convertBytes('sample_browser.pdf', bytes)
  assert.equal(plain.sourceFormat, 'pdf')
  assert.equal(plain.pageCount, 1)
  assert.equal(plain.pages[0].textSpans, undefined)
  assert.equal(plain.partial, false)
  assert.equal(plain.provenance.runtime, 'node')
  assert.match(plain.provenance.sourceSha256, /^[0-9a-f]{64}$/)
  assert.equal(plain.provenance.textSpanOrigin, undefined)

  const report = await convertBytes('sample_browser.pdf', new Uint8Array(bytes), { textSpans: true })
  const [page] = report.pages
  assert.deepEqual(page.viewBox, [0, 0, 612, 792])
  assert.match(page.svg, /<svg[\s>][\s\S]*<\/svg>\s*$/)
  assert.ok(page.textSpans.length > 0)
  assert.match(page.textSpans.map((span) => span.text).join(' '), /Browser PDF preview/)
  for (const span of page.textSpans) {
    assert.equal(span.transform.length, 6)
    assert.ok(span.width > 0 && span.height > 0 && span.fontSize > 0)
  }
  assert.equal(report.provenance.textSpanOrigin, 'converter')
  assert.equal(report.provenance.sourceSha256, plain.provenance.sourceSha256)

  const limited = await convertBytes('sample_browser.pdf', bytes, { textSpans: true, maxTotalTextBytes: 3 })
  assert.deepEqual(limited.pages[0].textSpans, [])
  assert.equal(limited.pages[0].textSpansTruncated, true)
  assert.equal(limited.partial, true)
  // The page itself is complete.
  assert.equal(limited.pages[0].svg, report.pages[0].svg)
})

test('convertBytes refuses formats it cannot read from memory', async () => {
  // The in-memory route has no temporary-file fallback: a DXF is refused
  // with unsupported_input rather than written to disk and converted.
  await assert.rejects(
    convertBytes('drawing.dxf', Buffer.from('0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n')),
    (error) => {
      assert.equal(errorCode(error.message), 'unsupported_input')
      assert.match(error.message, /Flat OPC/)
      return true
    },
  )
  await assert.rejects(convertBytes('x.pdf', Buffer.alloc(10), { maxInputBytes: 4 }), (error) => {
    assert.equal(errorCode(error.message), 'limit_exceeded')
    return true
  })
  // Options are checked before the work starts, as convert() checks them.
  assert.throws(() => convertBytes('x.pdf', Buffer.alloc(10), { maxPages: -1 }), (error) => {
    assert.equal(error.code, 'InvalidArg')
    return true
  })
})

test('preview returns opt-in text spans estimated from the SVG', async () => {
  const report = await preview(samplePdf, { textSpans: true })
  const [page] = report.pages
  assert.ok(page.textSpans.length > 0)
  assert.equal(page.textSpansTruncated, false)
  assert.match(page.textSpans.map((span) => span.text).join(' '), /Browser PDF preview/)
  assert.equal(report.partial, false)
  assert.equal(report.provenance.textSpanOrigin, 'svg-estimate')
  const plain = await preview(samplePdf)
  assert.equal(plain.pages[0].textSpans, undefined)
  assert.equal(plain.provenance, undefined)
  const limited = await preview(samplePdf, { textSpans: true, maxTotalTextBytes: 3 })
  assert.deepEqual(limited.pages[0].textSpans, [])
  assert.equal(limited.pages[0].textSpansTruncated, true)
  assert.equal(limited.partial, true)
})

test('checkSvg returns findings, edits and limitations as values', async () => {
  const result = await checkSvg(LABEL)
  assert.equal(result.ok, false)
  assert.ok(result.report.issues.some((issue) => issue.kind === 'text-overflow'))
  assert.equal(typeof result.report.textLines, 'number')
  assert.ok(result.limitations.length >= 2)
  assert.equal(result.edits, undefined)

  const edited = LABEL.replace('fill="#eee"', 'fill="#f00"')
  const compared = await checkSvg(Buffer.from(edited), { before: LABEL, allow: ['label'], protect: true })
  assert.deepEqual(compared.unexpectedEdits, ['box'])
  assert.equal(compared.edits.changed[0][0], 'box')
  assert.ok(compared.report.issues.some((issue) => issue.kind === 'unexpected-edit'))
  assert.equal(compared.protected.status, 'changed')
  assert.ok(compared.protected.preservation.changedPixels > 0)

  assert.throws(() => checkSvg(LABEL, { before: LABEL, protect: true, approve: [{ x: 0, y: 0, width: 0, height: 1 }] }), (error) => {
    assert.equal(error.code, 'InvalidArg')
    return true
  })
})

test('renderSvg and svgSimilarity draw and compare without command output', async () => {
  const rendered = await renderSvg(LABEL)
  assert.ok(Buffer.isBuffer(rendered.png))
  assert.deepEqual([...rendered.png.subarray(0, 4)], [0x89, 0x50, 0x4e, 0x47])
  assert.ok(rendered.width > 0 && rendered.height > 0)
  assert.equal(rendered.frame, undefined)

  const score = await svgSimilarity(LABEL, rendered.png, { differenceImage: true })
  assert.ok(score.pixels > 0.99, JSON.stringify(score))
  assert.ok(score.structure > 0.95)
  assert.ok(score.svgTokens > 0)
  assert.ok(Buffer.isBuffer(score.drawingPng))
  assert.ok(Buffer.isBuffer(score.differencePng))
  assert.ok(score.limitations.length > 0)

  const folder = await temporaryFolder()
  try {
    const reference = path.join(folder, 'reference.png')
    await writeFile(reference, rendered.png)
    const fromPath = await svgSimilarity(LABEL, reference)
    assert.equal(fromPath.differencePng, undefined)
    assert.ok(fromPath.pixels > 0.99)
  } finally {
    await rm(folder, { recursive: true, force: true })
  }

  await assert.rejects(renderSvg('<svg'), (error) => {
    assert.equal(errorCode(error.message), 'invalid_input')
    return true
  })
})

test('prompt returns the page bundle and its text', async () => {
  const folder = await temporaryFolder()
  try {
    const input = path.join(folder, 'label.svg')
    await writeFile(input, LABEL)
    const result = await prompt(input, { mode: 'text', format: 'xml' })
    assert.equal(result.pageCount, 1)
    assert.equal(result.mode, 'text')
    assert.equal(result.partial, false)
    assert.deepEqual(result.omitted, [])
    assert.equal(result.pages[0].text[0].text, 'A label that is too long')
    assert.equal(typeof result.pages[0].approxTokens, 'number')
    assert.match(result.text, /A label that is too long/)
    const outline = await prompt(input, { mode: 'outline', pages: [1] })
    assert.ok(outline.pages[0].outline.some((item) => item.id === 'box'))
    assert.equal(outline.text, undefined)
    assert.throws(() => prompt(input, { mode: 'nope' }), (error) => error.code === 'InvalidArg')
    await assert.rejects(prompt(input, { pages: '3' }), (error) => errorCode(error.message) === 'invalid_input')
  } finally {
    await rm(folder, { recursive: true, force: true })
  }
})
