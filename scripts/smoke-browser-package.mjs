// Check an installed document-svg-browser package in Node.js: convert the
// four kinds of files it reads. Copy it into the project that has the package
// installed and run it there:
//
//   node smoke-browser-package.mjs SAMPLES
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'

import { convertBytes } from 'document-svg-browser/node'

const samples = process.argv[2]
let pages = 0
for (const kind of ['pdf', 'docx', 'xlsx', 'pptx']) {
  const report = await convertBytes(`sample.${kind}`, await readFile(join(samples, `sample.${kind}`)))
  assert.equal(report.sourceFormat, kind)
  assert.ok(report.pageCount > 0 && report.pages.length === report.pageCount, kind)
  for (const page of report.pages) assert.match(page.svg, /<svg[\s>][\s\S]*<\/svg>\s*$/, kind)
  pages += report.pageCount
}
await assert.rejects(convertBytes('drawing.dxf', new Uint8Array([48, 10])))
console.log(`document-svg-browser: 4 files, ${pages} pages on Node.js ${process.version} ${process.platform} ${process.arch}`)
