// Check an installed document-svg package the way an application uses it:
// load it from another folder, and convert one small file of each kind.
//
//   node scripts/smoke-package.cjs PROJECT SAMPLES
//
// PROJECT holds node_modules/document-svg; SAMPLES is samples/source. It needs
// nothing from this repository, so a container without the checkout can run it.
const assert = require('node:assert/strict')
const { readdirSync } = require('node:fs')
const { createRequire } = require('node:module')
const { join, resolve } = require('node:path')

const [project, samples] = process.argv.slice(2).map((path) => resolve(path))
const load = createRequire(join(project, 'package.json'))
const wanted = ['sample.pdf', 'sample.docx', 'sample.xlsx', 'sample.pptx', 'sample.drawio', 'sample.dxf']

async function main() {
  const { preview, convert } = load('document-svg')
  assert.equal(typeof convert, 'function')
  const present = new Set(readdirSync(samples))
  let pages = 0
  for (const name of wanted) {
    assert.ok(present.has(name), `${samples} has no ${name}`)
    const report = await preview(join(samples, name))
    assert.ok(report.pageCount > 0 && report.pages.length === report.pageCount, name)
    for (const page of report.pages) assert.match(page.svg, /<svg[\s>][\s\S]*<\/svg>\s*$/, name)
    pages += report.pageCount
  }
  await assert.rejects(preview(join(samples, 'no-such-file.pdf')))
  const { version } = load('document-svg/package.json')
  const libc = process.platform === 'linux' ? process.report.getReport().header.glibcVersionRuntime ?? 'musl' : ''
  const loaded = Object.keys(require.cache).filter((path) => path.endsWith('.node')).map((path) => path.split(/[\\/]/).pop())
  console.log(`document-svg ${version}: ${wanted.length} files, ${pages} pages on Node.js ${process.version} ${process.platform} ${process.arch} ${libc} with ${loaded.join(', ')}`)
}

main().catch((error) => {
  console.error(error)
  process.exitCode = 1
})
