// Load the built browser package in Node and convert the browser smoke fixture
// (tests/fixtures/sample_browser.pdf, described by browser_smoke.provenance.json).
// Run after `npm run build:wasm`; it fails if the module does not load, the
// conversion throws, or the page does not carry the fixture's text.
import { readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const pkg = new URL('../web/pkg/', import.meta.url)
const { default: initializeWasm, convert_document } = await import(new URL('document_svg_wasm.js', pkg))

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
