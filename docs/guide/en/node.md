# Node.js

The `document-svg` npm package converts files from Node.js, Electron and server-side TypeScript without blocking the event loop.

Conversion runs on a libuv worker thread, so your event loop keeps serving requests while a document is converted. This guide shows the API, then complete examples for an Express upload preview, an Electron app and a build script.

## Before you begin {#before}

- Node.js 18 or newer on Windows, macOS or Linux (x64 or Arm64).
- The package installed with optional dependencies enabled, so npm also installs the native package for your system. See [Installation](installation.md#node).

```bash
npm install document-svg
```

## Quick example {#quick}

```javascript
const { preview } = require('document-svg')

preview('report.pdf').then((result) => {
  console.log(result.pageCount, 'pages')
  const svgText = result.pages[0].svg   // the first page, as SVG text
})
```

## The API {#api}

```javascript
const { convert, preview, reverse, transform } = require('document-svg')
// or, in an ES module or TypeScript:
import { convert, preview, reverse, transform } from 'document-svg'
```

| Function | Returns | What it does |
|---|---|---|
| `preview(file, options?)` | `Promise<PreviewReport>` | Every page as SVG text, in memory. Nothing is written to disk. |
| `convert(file, folder, options?)` | `Promise<ConversionReport>` | Writes `page-NNNN.svg` and `conversion.json` to a new or empty folder. |
| `reverse(svgOrFolder, file, options?)` | `Promise<ReverseReport>` | Packages SVG pages as PPTX, DOCX, XLSX, PDF, draw.io, DXF, PNG and more. |
| `transform(svg, options?)` | `string` | Tidies an SVG string. Synchronous. |

The installed version is `require('document-svg/package.json').version`.

A second entry point, `document-svg/preview-ui`, has browser helpers for showing the pages. It contains no native code, so a bundler can put it in front-end code:

| Function | What it does |
|---|---|
| `createSvgPreviewUrl(svg)` | Checks the SVG and returns a Blob URL for an `<img>`. |
| `revokeSvgPreviewUrl(url)` | Releases that URL when the image goes away. |
| `createSvgPreviewDataUrl(svg)` | A `data:` URL, for handing a page to another window or process. |
| `copySvgToClipboard(svg)` | Copies the image (or its source where images cannot be copied). Call it from a click. |
| `copySvgSourceToClipboard(svg)` | Copies the SVG source as text. |

The reports use camelCase: `pageCount`, `sourceFormat`, `needsReview`, `pages[].widthPoints`. TypeScript types (`PreviewReport`, `ConvertOptions` and the rest) come with the package.

## preview() {#preview}

```javascript
const { preview } = require('document-svg')

async function main() {
  const result = await preview('proposal.docx', { maxPages: 30 })
  console.log(`${result.sourceFormat}: ${result.pageCount} pages`)

  for (const page of result.pages) {
    console.log(page.number, `${page.widthPoints}×${page.heightPoints} pt`, page.warnings)
  }
  if (result.needsReview) {
    console.warn('Approximated:', result.warnings)
  }
}

main().catch((error) => {
  console.error(error.message)
  process.exitCode = 1
})
```

## Options {#options}

`preview()` and `convert()` take the same options; `preview()` adds two memory limits for the returned SVG.

| Option | Default | What it does |
|---|---|---|
| `jobs` | `1` | PDF pages converted at once. |
| `maxPages` | `10000` | Most pages, slides or sheets. |
| `maxInputBytes` | 512 MiB | Largest input file. Lower it for uploads. |
| `maxZipEntryBytes` | 128 MiB | Largest expanded part inside a PDF or ZIP-based file. |
| `maxXmlEvents` | `5000000` | Most XML parser steps per part. |
| `precision` | `5` | Decimal places in coordinates. |
| `includeMetadata` | `true` | `false` leaves the provenance metadata out. |
| `outlineEmbeddedPdfText` | `false` | Draw embedded PDF fonts as outlines. |
| `embedDrawioSource` | `false` | Keep the draw.io source in each SVG. |
| `rasterTones` | `8` | Gray levels for traced images, 1–16. |
| `rasterFidelity` | `'standard'` | `'high'` traces images more closely. |
| `stencilPaths` | none | draw.io shape libraries. |
| `svgz` | `false` | `convert()` only: gzip-compressed pages. |
| `maxSvgBytes` | 64 MiB | `preview()` only: largest SVG for one page. |
| `maxTotalSvgBytes` | 256 MiB | `preview()` only: largest total for all pages. |

## Example: upload preview with Express {#express}

The server converts the upload and returns the pages as JSON. The browser shows each page through an `<img>`.

```javascript
// server.js
const express = require('express')
const { mkdtemp, writeFile, rm } = require('node:fs/promises')
const { tmpdir } = require('node:os')
const path = require('node:path')
const { preview } = require('document-svg')

const app = express()
const ALLOWED = new Set(['.pdf', '.docx', '.xlsx', '.pptx'])

app.post('/preview/:name', express.raw({ type: '*/*', limit: '20mb' }), async (req, res) => {
  const ext = path.extname(req.params.name).toLowerCase()
  if (!ALLOWED.has(ext)) return res.status(415).json({ error: 'Upload a PDF, Word, Excel or PowerPoint file.' })

  const dir = await mkdtemp(path.join(tmpdir(), 'preview-'))
  try {
    const file = path.join(dir, 'upload' + ext)
    await writeFile(file, req.body)
    const result = await preview(file, {
      maxInputBytes: 20 * 1024 * 1024,
      maxPages: 50,
      maxTotalSvgBytes: 64 * 1024 * 1024,
    })
    res.json({
      needsReview: result.needsReview,
      pages: result.pages.map(({ number, svg, warnings }) => ({ number, svg, warnings })),
    })
  } catch (error) {
    res.status(422).json({ error: error.message })
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

app.use(express.static('public'))
app.listen(3000)
```

```javascript
// public/app.js (bundled, so the import resolves)
import { createSvgPreviewUrl, revokeSvgPreviewUrl } from 'document-svg/preview-ui'

const urls = []
async function show(file) {
  urls.splice(0).forEach(revokeSvgPreviewUrl)
  const res = await fetch('/preview/' + encodeURIComponent(file.name), { method: 'POST', body: file })
  const data = await res.json()
  if (!res.ok) throw new Error(data.error)
  pages.replaceChildren(...data.pages.map((page) => {
    const img = new Image()
    img.alt = `Page ${page.number}`
    img.src = createSvgPreviewUrl(page.svg)
    urls.push(img.src)
    return img
  }))
}
```

The `<img>` element draws the SVG but never runs anything inside it, and the Blob URL keeps the page off your HTML. That is why the examples never write SVG text into `innerHTML`.

## Example: Electron {#electron}

Convert in the main process and send the SVG text to the renderer over IPC:

```javascript
// main.js
const { app, BrowserWindow, dialog, ipcMain } = require('electron')
const { preview } = require('document-svg')

ipcMain.handle('open-document', async () => {
  const { canceled, filePaths } = await dialog.showOpenDialog({
    filters: [{ name: 'Documents', extensions: ['pdf', 'docx', 'xlsx', 'pptx', 'drawio', 'dxf'] }],
  })
  if (canceled) return null
  const result = await preview(filePaths[0], { maxPages: 200 })
  return { pages: result.pages.map((p) => p.svg), needsReview: result.needsReview }
})
```

```javascript
// preload.js
const { contextBridge, ipcRenderer } = require('electron')
contextBridge.exposeInMainWorld('docs', { open: () => ipcRenderer.invoke('open-document') })
```

> [!WARNING]
> In the renderer, show each SVG with `createSvgPreviewUrl()` as in the Express example. Keep `contextIsolation` on and `nodeIntegration` off; the renderer never needs the native module.

## Example: a build script {#build}

Convert every document in `docs/` into SVG for a static site, and fail the build if a page needs review:

```javascript
// scripts/docs-to-svg.mjs
import { readdir } from 'node:fs/promises'
import path from 'node:path'
import { convert } from 'document-svg'

const files = (await readdir('docs')).filter((f) => /\.(pdf|docx|pptx|xlsx|drawio)$/i.test(f))
let flagged = 0
for (const name of files) {
  const out = path.join('public/previews', path.parse(name).name)
  const report = await convert(path.join('docs', name), out, { precision: 3, includeMetadata: false })
  const pages = report.pages.filter((p) => p.warningCount > 0).map((p) => p.number)
  if (pages.length) {
    flagged++
    console.warn(`${name}: check pages ${pages.join(', ')}`)
  }
}
process.exitCode = flagged ? 1 : 0
```

## Errors {#errors}

Every function rejects (or, for `transform()`, throws) an `Error`. Its `message` starts with the kind of problem:

| Message starts with | When |
|---|---|
| `invalid input` | The file or an argument is invalid, for example the output folder is not empty. |
| `unsupported input` | The format was not recognised or a feature is not supported. |
| `safety limit exceeded` | A limit such as `maxInputBytes` or `maxPages` was reached. |
| `I/O error` | A file could not be read or written. |

```javascript
try {
  await preview(file, { maxInputBytes: 20 * 1024 * 1024 })
} catch (error) {
  if (error.message.startsWith('safety limit exceeded')) return tooLarge()
  if (error.message.startsWith('unsupported input')) return notSupported()
  throw error
}
```

## Platforms and bundlers {#platforms}

- Prebuilt native modules ship for macOS (x64, Arm64), Windows (x64, Arm64) and Linux (x64, Arm64, glibc and musl), so Alpine images work. The oldest versions, and what works on other systems, are in [Systems with a ready-made build](installation.md#platforms).
- When no native module loads, `require('document-svg')` throws an error whose `code` says why (releases after 2.4.0): `DOCSVG_NATIVE_PACKAGE_MISSING` (left out by the installation, or `node_modules` came from another system), `DOCSVG_NATIVE_LOAD_FAILED` (installed, but the system refused it) or `DOCSVG_UNSUPPORTED_PLATFORM`. The message names the package and what to do.
- Mark `document-svg` as external in server bundles (`external: ['document-svg']` in esbuild, `serverExternalPackages` in Next.js), so the bundler leaves the native module alone.
- `document-svg/preview-ui` is plain JavaScript and can be bundled for the browser.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Keep optional dependencies.** Installing with `--no-optional` or `--omit=optional`, or copying `node_modules` from another system, leaves the native package out: `Cannot find module 'document-svg-…'`.

> [!WARNING]
> **Convert in the main process.** In Electron, call document-svg from the main process or a utility process, never from a renderer, and unpack the native package from `asar`. See [Electron](#electron).

> [!WARNING]
> **Keep the package out of server bundles.** Mark `document-svg` as external so the bundler leaves the native module alone. See [Platforms and bundlers](#platforms).

> [!WARNING]
> **Never insert SVG text into your HTML.** Show each page through an `<img>` with `createSvgPreviewUrl()`. See [Showing pages in a web page](web.md#safety).

> [!WARNING]
> **The output folder must be new or empty.** `convert()` rejects with `invalid input` before it writes anything into a folder that has files in it.

## Related pages {#related}

- [Reference: Node.js](https://ryusui-hiro.github.io/document-svg/reference.html#node): Every function, option and type.
- [Showing pages in a web page](web.md): Blob URLs, React and the browser viewer.
- [Reading conversion reports](reports.md): What `pageCount`, `needsReview` and the warnings mean.
- [Python](python.md): The same API for Python.
