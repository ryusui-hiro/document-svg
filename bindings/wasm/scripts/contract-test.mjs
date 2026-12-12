// Check the browser package against the shared SDK contract
// (tests/fixtures/sdk-capabilities/contract.json) without a browser or a
// WebAssembly build: error codes, key naming, version checks, the
// sourceFormat type, the public event names and the cache-busting suffixes.
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'

import {
  BROWSER_PACKAGE_VERSION,
  BROWSER_SOURCE_FORMATS,
  checkVersions,
  errorCode,
  normalizeKeys,
} from '../web/docsvg-contract.js'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const web = new URL('../web/', import.meta.url)
const contract = JSON.parse(await readFile(`${root}tests/fixtures/sdk-capabilities/contract.json`, 'utf8'))
const packageJson = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'))
const cargo = await readFile(new URL('../Cargo.toml', import.meta.url), 'utf8')

// Versions: the glue, the npm package and the crate agree.
assert.equal(BROWSER_PACKAGE_VERSION, packageJson.version)
assert.match(cargo, new RegExp(`^version = "${BROWSER_PACKAGE_VERSION.replaceAll('.', '\\.')}"$`, 'm'))
assert.equal(packageJson.private, true, 'publishing the browser package needs a maintainer decision')

// Formats read from memory.
assert.deepEqual([...BROWSER_SOURCE_FORMATS], contract.bytes_formats.map((format) => format.source_format))
const types = await readFile(new URL('index.d.ts', web), 'utf8')
const declared = types.match(/export type BrowserSourceFormat =([^\n]+)/)
assert.deepEqual([...declared[1].matchAll(/'([^']+)'/g)].map((match) => match[1]), [...BROWSER_SOURCE_FORMATS])

// Error codes.
const declaredCodes = [...types.match(/export type BrowserErrorCode =([\s\S]*?)\n\n/)[1].matchAll(/'([^']+)'/g)].map((m) => m[1])
assert.deepEqual(declaredCodes, contract.error_codes.map((code) => code.code))
for (const code of contract.error_codes) {
  if (code.message_prefix) assert.equal(errorCode(`${code.message_prefix}detail`), code.code)
}
assert.equal(errorCode('anything else'), 'internal')
assert.equal(errorCode(undefined), 'internal')

// Key naming.
for (const [snake, camel] of Object.entries(contract.naming.examples)) {
  assert.deepEqual(normalizeKeys({ [snake]: [{ [snake]: 1 }] }, 'camel'), { [camel]: [{ [camel]: 1 }] })
  assert.deepEqual(normalizeKeys({ [camel]: 'id_value' }, 'snake'), { [snake]: 'id_value' })
}
assert.throws(() => normalizeKeys({}, 'kebab'), TypeError)

// Version checks.
const info = { packageVersion: BROWSER_PACKAGE_VERSION, coreVersion: BROWSER_PACKAGE_VERSION }
assert.deepEqual(checkVersions(BROWSER_PACKAGE_VERSION, info), { ok: true, mismatches: [] })
const stale = checkVersions(BROWSER_PACKAGE_VERSION, { ...info, coreVersion: '0.0.1' })
assert.equal(stale.ok, false)
assert.deepEqual(stale.mismatches.map((item) => item.component), ['core'])
assert.equal(checkVersions(BROWSER_PACKAGE_VERSION, undefined).mismatches.length, 2)

// Public events: the viewer dispatches every contract event, typed in index.d.ts.
const viewer = await readFile(new URL('docsvg-viewer.js', web), 'utf8')
for (const name of contract.host_events.names) {
  assert.match(viewer, new RegExp(`#emit\\('${name}'|#fail\\(`), name)
  assert.match(types, new RegExp(`'${contract.host_events.dom_event_prefix}${name}': CustomEvent<`), name)
}
assert.match(viewer, /#emit\('error'/)
assert.doesNotMatch(viewer, /from '\.\/pkg\//, 'the viewer must not load WebAssembly on the UI thread')

// One cache-busting suffix across the viewer, worker, entry and examples.
const files = [
  new URL('docsvg-viewer.js', web),
  new URL('docsvg-worker.js', web),
  new URL('index.js', web),
  new URL('../examples/static-host/index.html', import.meta.url),
  new URL('../examples/static-host/host.js', import.meta.url),
  new URL(`file://${root}examples/static-viewer/index.html`),
  new URL(`file://${root}examples/static-viewer/app.js`),
]
const suffixes = new Set()
for (const file of files) {
  for (const match of (await readFile(file, 'utf8')).matchAll(/browser-viewer-\d+/g)) suffixes.add(match[0])
}
assert.equal(suffixes.size, 1, `cache suffixes differ: ${[...suffixes].join(', ')}`)

console.log(`browser contract holds: ${contract.error_codes.length} error codes, ${BROWSER_SOURCE_FORMATS.length} in-memory formats, ${contract.host_events.names.length} host events`)
