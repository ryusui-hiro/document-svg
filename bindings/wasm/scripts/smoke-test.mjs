// Load the built browser package in Node and convert the browser smoke fixture
// (tests/fixtures/sample_browser.pdf, described by browser_smoke.provenance.json).
// Run after `npm run build:wasm`; it fails if the module does not load, the
// conversion throws, or the page does not carry the fixture's text.
import { readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const pkg = new URL('../web/pkg/', import.meta.url)
const { default: initializeWasm, convert_document, index_document, resolve_annotations, hit_test, map_point, reanchor_annotations } =
  await import(new URL('document_svg_wasm.js', pkg))

const provenance = JSON.parse(await readFile(`${root}tests/fixtures/browser_smoke.provenance.json`, 'utf8'))
const [[fixture]] = Object.entries(provenance.sha256)

await initializeWasm({ module_or_path: await readFile(new URL('document_svg_wasm_bg.wasm', pkg)) })

const bytes = new Uint8Array(await readFile(`${root}${fixture}`))
const pages = []
const report = convert_document('sample_browser.pdf', bytes, {}, (page) => pages.push(page))

assert.equal(report.sourceFormat, 'pdf')
assert.equal(report.pageCount, 1)
assert.equal(pages.length, 1)
const [page] = pages
assert.match(page.svg, /<svg[\s>][\s\S]*<\/svg>\s*$/)
assert.ok(page.widthPoints === 612 && page.heightPoints === 792, `unexpected page size ${page.widthPoints}x${page.heightPoints}`)
const text = page.textSpans.map((span) => span.text).join(' ')
assert.match(text, /Browser PDF preview/, `the page text was ${JSON.stringify(text)}`)

console.log(`converted ${fixture} in WebAssembly: ${pages.length} page, ${page.svg.length} SVG bytes, text "${text}"`)

// The annotation SDK on the same fixtures as the Rust and Node.js tests
// (tests/fixtures/sdk): index PDF bytes, resolve the fixture annotations,
// take a pixel point to page points, and carry annotations to a new revision.
const sdk = `${root}tests/fixtures/sdk/`
const cases = JSON.parse(await readFile(`${sdk}cases.json`, 'utf8'))
const indexFixture = async (name) => {
  const entry = cases.documents.find((document) => document.name === name)
  return index_document(entry.file.split('/').pop(), new Uint8Array(await readFile(`${sdk}${entry.file}`)), { documentId: entry.documentId })
}
const rotated = await indexFixture('rotated-cropped')
assert.equal(rotated.manifest.pages[0].sourceSpace.rotation, 90)
const rotatedCase = cases.resolve.find((entry) => entry.document === 'rotated-cropped')
const resolutions = resolve_annotations(JSON.parse(await readFile(`${sdk}${rotatedCase.sidecar}`, 'utf8')), rotated)
for (const [id, expected] of Object.entries(rotatedCase.expected)) {
  assert.equal(resolutions.find((entry) => entry.annotationId === id).status, expected, id)
}
const viewport = { width: 1440, height: 1080, devicePixelRatio: 2 }
const [x, y] = map_point(rotated, 'page-0001', 166, 316, 'page-pt', 'pixel', { viewport })
assert.equal(hit_test(rotated, 'page-0001', x, y, { space: 'pixel', viewport }).hits[0].elementId, 'pdf-text-1-6')
const reportCase = cases.reanchor.find((entry) => entry.from === 'report-v1')
const results = reanchor_annotations(
  JSON.parse(await readFile(`${sdk}${reportCase.sidecar}`, 'utf8')),
  await indexFixture('report-v1'),
  await indexFixture('report-v2'),
)
for (const [id, expected] of Object.entries(reportCase.expected)) {
  assert.equal(results.find((entry) => entry.annotationId === id).status, expected, id)
}
console.log(`annotation SDK in WebAssembly: ${resolutions.length} annotations resolved, ${results.length} re-anchored`)
