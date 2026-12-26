// Node.js entry of the WebAssembly package, for systems that have no
// ready-made native module (32-bit Arm, FreeBSD, Android, RISC-V, Node.js
// inside a browser, ...). It needs nothing but Node.js itself:
//
//   import { convertBytes } from 'document-svg-browser/node'
//
// convertBytes() has the name, arguments and report of convertBytes() in the
// native document-svg package, and reads the same formats: PDF, Word, Excel
// and PowerPoint.
import { readFile } from 'node:fs/promises'

import initializeWasm, { build_info, convert_document } from './pkg/document_svg_wasm.js'
import { BROWSER_PACKAGE_VERSION, checkVersions, versionMismatchMessage } from './docsvg-contract.js'

let initialization

async function initialize() {
  const module = await readFile(new URL('./pkg/document_svg_wasm_bg.wasm', import.meta.url))
  await initializeWasm({ module_or_path: module })
  const check = checkVersions(BROWSER_PACKAGE_VERSION, build_info())
  if (!check.ok) throw new Error(versionMismatchMessage(check))
}

/**
 * Convert a document held in memory. The conversion itself is synchronous and
 * blocks the event loop; run it in a worker thread on a server.
 */
export async function convertBytes(fileName, bytes, options) {
  initialization ??= initialize()
  await initialization
  const { textSpans: withTextSpans = false, ...conversion } = options ?? {}
  const pages = []
  const report = convert_document(fileName, new Uint8Array(bytes), conversion, ({ textSpans, ...page }) => {
    pages.push(withTextSpans ? { ...page, textSpans } : page)
  })
  return {
    ...report,
    pages,
    needsReview: report.warnings.length > 0 || pages.some((page) => page.warningCount > 0),
  }
}
