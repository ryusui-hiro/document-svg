// Embeds <docsvg-viewer> from a configurable base path and listens to its
// public events. Nothing here touches the viewer's shadow root or the
// worker's internal messages.
import { BROWSER_PACKAGE_VERSION } from '../../web/index.js?v=browser-viewer-5'

const viewer = document.querySelector('docsvg-viewer')
const list = document.getElementById('events')

function log(text) {
  const item = document.createElement('li')
  item.textContent = text
  list.append(item)
}

// The same as the base-path attribute; workerUrl and wasmUrl can point at
// other locations, such as a CDN path on the same origin.
// viewer.assets = { basePath: '/static/docsvg/web/' }

viewer.addEventListener('docsvg-ready', (event) => {
  const { versions, source } = event.detail
  log(`ready: ${source} with module ${versions.packageVersion}, core ${versions.coreVersion}, revision ${versions.buildRevision} (glue ${BROWSER_PACKAGE_VERSION})`)
})
viewer.addEventListener('docsvg-page', (event) => {
  const { number, widthPoints, heightPoints, textSpanCount, warnings } = event.detail
  log(`page ${number}: ${widthPoints} x ${heightPoints} pt, ${textSpanCount} text spans, ${warnings.length} warnings`)
})
viewer.addEventListener('docsvg-done', (event) => {
  const { report } = event.detail
  log(`done: ${report.sourceFormat}, ${report.pageCount} pages, ${report.warnings.length} warnings`)
})
viewer.addEventListener('docsvg-error', (event) => {
  const { code, message, pagesShown } = event.detail
  log(`error ${code} after ${pagesShown} pages: ${message}`)
})
viewer.addEventListener('docsvg-replace', (event) => {
  log(`replace: ${event.detail.previous} -> ${event.detail.source}${event.detail.cancelled ? ' (previous conversion cancelled)' : ''}`)
})
viewer.addEventListener('docsvg-close', (event) => {
  log(`close: ${event.detail.source} (${event.detail.reason})`)
})
