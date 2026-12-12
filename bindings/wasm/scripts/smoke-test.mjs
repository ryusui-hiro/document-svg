// Load the built browser package in Node and convert the browser smoke fixture
// (tests/fixtures/sample_browser.pdf, described by browser_smoke.provenance.json).
// Run after `npm run build:wasm`; it fails if the module does not load, the
// conversion throws, or the page does not carry the fixture's text.
import { readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const pkg = new URL('../web/pkg/', import.meta.url)
const {
  default: initializeWasm,
  build_info,
  capabilities,
  convert_document,
  transform_svg,
  index_document,
  resolve_annotations,
  hit_test,
  map_point,
  reanchor_annotations,
  plan_recipe,
  apply_recipe,
  open_session,
  replay_session,
  reopen_session,
  session_identity,
} = await import(new URL('document_svg_wasm.js', pkg))
const { BROWSER_PACKAGE_VERSION, checkVersions } = await import(new URL('../web/docsvg-contract.js', import.meta.url))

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

// The module, its core and the glue are the same version.
const versions = build_info()
assert.deepEqual(checkVersions(BROWSER_PACKAGE_VERSION, versions), { ok: true, mismatches: [] })

// The capability table lists what the browser can do and why the rest is
// missing; keys are camelCase, values match the shared contract.
const contract = JSON.parse(await readFile(`${root}tests/fixtures/sdk-capabilities/contract.json`, 'utf8'))
const table = capabilities()
assert.equal(table.runtime, 'wasm')
assert.equal(table.package.name, 'document-svg-browser')
assert.equal(table.core.version, versions.coreVersion)
assert.deepEqual(table.operations.map((operation) => operation.id), contract.operations)
for (const id of contract.native_only_operations) {
  const operation = table.operations.find((item) => item.id === id)
  assert.equal(operation.status, 'unsupported', id)
  assert.ok(operation.reason, id)
}
assert.deepEqual(
  table.inputFormats.map((format) => format.id),
  contract.bytes_formats.map((format) => format.source_format),
)
assert.ok(table.inputFormats.every((format) => format.routes.path === 'unsupported'))

// transform_svg is docsvg transform for one string.
const tidy = transform_svg('<svg xmlns="http://www.w3.org/2000/svg"><metadata>x</metadata><rect width="1.23456" height="1"/></svg>', {
  removeMetadata: true,
  precision: 2,
})
assert.doesNotMatch(tidy, /metadata/)
assert.match(tidy, /1\.23/)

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

// An inspection recipe on the recipe fixtures (tests/fixtures/recipe): the
// same targets and proposals as in Rust and Node.js, applied once.
const recipes = `${root}tests/fixtures/recipe/`
const recipeCases = JSON.parse(await readFile(`${recipes}cases.json`, 'utf8'))
const recipeCase = recipeCases.runs.find((entry) => entry.name === 'undemonstrated')
const recipeDocuments = {}
for (const [role, file] of Object.entries(recipeCase.documents)) {
  recipeDocuments[role] = index_document(file.split('/').pop(), new Uint8Array(await readFile(`${recipes}${file}`)), {
    documentId: recipeCases.documentIds[file],
  })
}
const recipe = JSON.parse(await readFile(`${recipes}${recipeCase.recipe}`, 'utf8'))
const run = plan_recipe(recipe, recipeDocuments)
assert.equal(run.status, recipeCase.status)
for (const [step, text] of Object.entries(recipeCase.targets)) {
  assert.equal(run.targets.find((entry) => entry.stepId === step).text, text, step)
}
assert.deepEqual(run.proposals.map((proposal) => proposal.stepId), recipeCase.proposals)
const sidecar = { schemaVersion: '1.0', documentId: recipeDocuments.report.manifest.documentId, revision: 0, annotations: [] }
const applied = apply_recipe(run, sidecar, recipeDocuments)
assert.equal(applied.report.applied.length, recipeCase.proposals.length)
assert.equal(apply_recipe(run, applied.annotations, recipeDocuments).report.applied.length, 0)
console.log(`inspection recipe in WebAssembly: ${run.targets.length} targets, ${run.proposals.length} proposal applied once`)

// Annotation sessions on the session fixtures (tests/fixtures/sdk-session):
// the same scenarios, outcomes and re-created sessions as Rust and Node.js.
const sessionRoot = `${root}tests/fixtures/sdk-session/`
const readSession = async (name) => JSON.parse(await readFile(`${sessionRoot}${name}`, 'utf8'))
const sessionCases = await readSession('cases.json')
const codeOf = (outcome) => (outcome.status === 'rejected' ? outcome.rejection.code : outcome.status)
for (const [name, scenario] of Object.entries(sessionCases.scenarios)) {
  const document = await readSession(scenario.document)
  const options = { ...scenario.open }
  if (options.annotations) options.annotations = await readSession(options.annotations)
  const { session, outcomes } = replay_session(open_session(document, options), await readSession(scenario.commands), document)
  for (const [request, expected] of Object.entries(scenario.expected)) {
    const codes = outcomes.filter((outcome) => outcome.requestId === request).map(codeOf)
    assert.deepEqual(codes, [expected].flat(), `${name} ${request}`)
  }
  assert.deepEqual(session, await readSession(scenario.session), name)
}
const layoutB = await readSession('documents/layout-b.json')
assert.equal(session_identity(layoutB).displayRevision, sessionCases.displayRevisions['layout-b'])
const onB = sessionCases.layoutChange.reopenOnB
const reopened = reopen_session(await readSession(onB.from), layoutB, onB.options)
assert.deepEqual(reopened.report.needsRespecify, onB.report.needsRespecify)
assert.deepEqual(reopened.session, await readSession(onB.expected))
const wasmSession = open_session(await readSession('documents/layout-a.json'), { sessionId: 'w', permissions: { level: 'review' } })
for (const [operation, status] of Object.entries(sessionCases.capabilities.wasm)) {
  assert.equal(wasmSession.capabilities.operations[operation], status, operation)
}
console.log(`annotation sessions in WebAssembly: ${Object.keys(sessionCases.scenarios).length} scenarios replayed, ${reopened.report.needsRespecify.length} targets to specify again on the new layout`)
