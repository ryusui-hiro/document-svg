import initializeWasm, { build_info, convert_document } from './pkg/document_svg_wasm.js?v=browser-viewer-5'
import {
  BROWSER_PACKAGE_VERSION,
  checkVersions,
  errorCode,
  versionMismatchMessage,
} from './docsvg-contract.js?v=browser-viewer-5'

// The messages below are between this worker and docsvg-viewer.js only.
// Hosts listen to the viewer's docsvg-* events, which are the public contract.

let initialization
let initializedFrom

function errorMessage(error) {
  if (error instanceof Error) return error.message
  return String(error)
}

function moduleUrl(wasmUrl) {
  if (wasmUrl) return new URL(wasmUrl, self.location.href)
  return new URL('./pkg/document_svg_wasm_bg.wasm?v=browser-viewer-5', import.meta.url)
}

self.addEventListener('message', async (event) => {
  const message = event.data
  if (!message || message.type !== 'convert') return

  const { requestId, fileName, bytes, options = {}, wasmUrl, expectedVersion = BROWSER_PACKAGE_VERSION } = message
  let stage = 'initialize'
  let callbackFailed = false
  try {
    const url = moduleUrl(wasmUrl)
    if (initialization && initializedFrom !== url.href) {
      throw new Error(`this worker already loaded ${initializedFrom}; start a new worker for ${url.href}`)
    }
    initializedFrom = url.href
    initialization ??= initializeWasm({ module_or_path: url })
    await initialization
    const versions = build_info()
    for (const expected of new Set([BROWSER_PACKAGE_VERSION, expectedVersion])) {
      const check = checkVersions(expected, versions)
      if (!check.ok) {
        self.postMessage({ type: 'error', requestId, code: 'version_mismatch', message: versionMismatchMessage(check) })
        return
      }
    }
    self.postMessage({ type: 'ready', requestId, versions })
    stage = 'convert'
    const report = convert_document(fileName, new Uint8Array(bytes), options, (page) => {
      try {
        self.postMessage({ type: 'page', requestId, page })
      } catch (error) {
        callbackFailed = true
        throw error
      }
    })
    self.postMessage({ type: 'done', requestId, report })
  } catch (error) {
    console.error('document-svg worker conversion failed', error)
    const text = errorMessage(error)
    self.postMessage({
      type: 'error',
      requestId,
      code: callbackFailed ? 'callback_failed' : stage === 'initialize' ? 'internal' : errorCode(text),
      message: text,
      stack: error instanceof Error ? error.stack : undefined,
    })
  }
})
