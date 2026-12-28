# document-svg for Node.js

**Preview PDF, Word, Excel, PowerPoint, draw.io and CAD files as SVG pages in your Node.js or Electron app — locally, without Office.**

[Project site](https://ryusui-hiro.github.io/document-svg/) ·
[Formats](https://ryusui-hiro.github.io/document-svg/formats.html) ·
[Samples](https://ryusui-hiro.github.io/document-svg/samples.html) ·
Preview guides: [English](https://github.com/ryusui-hiro/document-svg/blob/main/bindings/node/docs/preview.en.md) ·
[日本語](https://github.com/ryusui-hiro/document-svg/blob/main/bindings/node/docs/preview.ja.md) ·
[简体中文](https://github.com/ryusui-hiro/document-svg/blob/main/bindings/node/docs/preview.zh-CN.md)

`document-svg` turns a document, diagram or drawing into ordinary SVG images,
one per page, that you can show in any browser. It also tells you, page by
page, what it could not reproduce exactly, so you can decide whether a preview
is good enough to show.

- **Files stay on your server.** Nothing is uploaded and there is no account.
- **Nothing inside a file is run.** Macros, scripts and external links are shown or skipped, never executed.
- **No Office, no viewer SDK, no headless browser.** One package handles Office files, PDFs, diagrams, CAD and 3D models, and many data formats.

The same converter is also available [for Python on PyPI](https://pypi.org/project/document-svg/)
and [for Rust, with the `docsvg` command, on crates.io](https://crates.io/crates/document-svg).

## Install

Requires Node.js 18 or newer.

```sh
npm install document-svg
```

Type definitions are included. Ready-made native code is installed for
Windows, macOS and Linux on x64 and ARM64, so you don't need Rust. Keep npm's
optional dependencies enabled: that is how the right one for your machine is
chosen.

The [oldest supported versions](https://ryusui-hiro.github.io/document-svg/installation.html#platforms)
are Windows 10, macOS 11, glibc 2.17 and musl 1.2 (Alpine). On other systems a
WebAssembly package converts PDF, Word, Excel and PowerPoint; the same page
shows how. If the native package is missing, the error names it and the
command that adds it.

The package goes into your project's `node_modules/document-svg`, and npm adds
one native package for your system next to it (for example
`node_modules/document-svg-darwin-arm64`). `npm ls document-svg` shows the
installed version.

Conversion runs in Node.js — on a server or in Electron's main process — and
does not block the event loop. Only the small `document-svg/preview-ui` helper
is meant for the browser.

## Get SVG pages for an in-app preview

`preview()` converts a file and gives you every page as SVG text. No output
folder is needed, and temporary files are removed before it returns.

```ts
import { preview } from "document-svg"

const result = await preview("slides.pptx", { maxPages: 100 })

const firstPageSvg = result.pages[0].svg
if (result.needsReview) {
  console.log("Some parts were approximated:", result.warnings)
}
```

Send the SVG to your frontend and show it as an image with
`document-svg/preview-ui`. This helper does not load native code, so it works
in a browser bundle:

```ts
import {
  createSvgPreviewUrl,
  revokeSvgPreviewUrl,
  copySvgToClipboard,
} from "document-svg/preview-ui"

const url = createSvgPreviewUrl(firstPageSvg)
image.src = url                     // an <img> element

// When the image is replaced or the view is closed:
revokeSvgPreviewUrl(url)

// From a button click: copies the image where supported, otherwise its source
await copySvgToClipboard(firstPageSvg)
```

Show pages as images rather than inserting SVG markup into the page. The
helpers do basic checks, but they are not a filter that makes any SVG
harmless. `createSvgPreviewDataUrl()` gives a `data:` URL when a Blob URL cannot
cross a boundary, and `copySvgSourceToClipboard()` always copies the source
text. Copying needs a secure page (HTTPS or localhost) and a user action.

A complete React component with cleanup and a copy button is in
[`examples/SvgPreview.tsx`](https://github.com/ryusui-hiro/document-svg/blob/main/bindings/node/examples/SvgPreview.tsx).

## Save SVG pages to a folder

```js
const { convert } = require("document-svg")

async function main() {
  const report = await convert("report.pdf", "out/report")
  console.log(report.pageCount, report.warnings)
}

main().catch(console.error)
```

The output folder must be new or empty. It receives `page-0001.svg`,
`page-0002.svg`, … and a `conversion.json` report.

Useful options:

- `maxPages` — stop after this many pages.
- `jobs` — convert several pages at once.
- `outlineEmbeddedPdfText` — for PDFs, draw text as shapes so it looks exactly
  like the original on any computer (the text can no longer be selected).
- `embedDrawioSource` — for draw.io files, keep the diagram inside each SVG so
  it can later be turned back into an editable diagram.

## Read the result before you share it

Every result has `warnings`: things that were approximated or left out, such
as a substituted font or an unsupported fill. Finishing without an error is not
the same as perfect. When there are warnings (`needsReview` is true for
`preview()`), have a person look at the pages.

For SXF drawings, `convert()` and `preview()` return the sheet diagnostics
on each page. `sourceReport` is optional: if the reader has no report, the
property is absent. Its contents match `pages[i].source_report` in
`conversion.json`, including the original snake_case keys.

```ts
const drawing = await preview("sheet.p21")
for (const page of drawing.pages) {
  const info = page.sourceReport
  if (info?.kind === "sxf-sheet" && info.partial) {
    console.warn(page.number, info['unsupported'], info['unresolved_references'], info['limits_reached'])
  }
}
```

A sheet can be missing geometry even if every text span was returned.
`drawing.partial` only reports text-span truncation when you request
`textSpans`. Keep checking `needsReview` and the warnings: a sheet with
`sourceReport.partial === false` can still use substitute fonts.

Text uses the fonts available where the SVG is shown, so it can look slightly
different on another computer.

## Turn SVG pages back into files

```js
const { reverse } = require("document-svg")

async function main() {
  await reverse("out/slides", "slides.pptx")   // a folder of pages
  await reverse("drawing.svg", "drawing.dxf")  // or a single SVG
}

main().catch(console.error)
```

The extension decides the format: PowerPoint, Word, Excel, draw.io, DXF,
G-code, Gerber, HP-GL and more. What comes back is how the pages look;
paragraphs, cells and formulas are not rebuilt. A draw.io diagram converted
with `embedDrawioSource` comes back editable.

## Tidy up an SVG

```js
const { transform } = require("document-svg")

const smaller = transform(svg, { minify: true, removeMetadata: true })
```

`transform()` can also recolour to one colour, make the SVG scale to its
container, and clean up paths and empty groups.

## Convert from memory

```js
const { convertBytes, errorCode } = require("document-svg")

const report = await convertBytes("upload.pdf", buffer, { textSpans: true })
for (const page of report.pages) {
  // page.svg, page.viewBox and, with textSpans, page.textSpans
}
```

`convertBytes()` reads PDF, Word, Excel, PowerPoint (with their macro-enabled
and template variants) and Flat OPC from a `Buffer` or `Uint8Array` without
temporary files. Any other format is refused with a message that
`errorCode()` maps to `unsupported_input`: give `preview()` a path instead.
With `textSpans: true` each page lists its text with a box and a transform
onto the page in points. The text limits (`maxPageTextSpans`,
`maxTotalTextSpans`, `maxTotalTextBytes`) cut the list short and set
`partial`; the SVG limits fail the call. `preview(path, { textSpans: true })`
adds the same list, estimated from the finished SVG.

## Check, draw and compare SVG

```js
const { checkSvg, renderSvg, svgSimilarity, prompt } = require("document-svg")

const check = await checkSvg(edited, { before: original, allow: ["title"], protect: true })
const { png } = await renderSvg(edited)
const score = await svgSimilarity(edited, "target.png")
const forModel = await prompt("report.pdf", { mode: "text", format: "markdown" })
```

These return what `docsvg check`, `render`, `similarity` and `prompt` print,
as values, and run on a worker thread. `check.ok` is not proof of correctness;
read `check.limitations` and `score.notes`.

## What this package can do

`capabilities()` lists the operations, formats, limits and error codes of
this package, each `supported`, `approximate`, `optional`, `unsupported` or
`unverified`, with the reason. Every result above carries `provenance`
(converter version, build revision, runtime and, for bytes, the SHA-256 of the
input). Errors keep their usual form; `errorCode(error.message)` gives the
code shared with Python, the browser and the command line, and
`normalizeKeys(value, "snake")` turns a result into the snake_case those use.

## Which files work?

PDF, Word, Excel and PowerPoint (current and older formats), OpenDocument,
e-mail, e-books, draw.io, Visio, Mermaid, PlantUML, DXF, Gerber, G-code, STL,
STEP, IFC, simulation meshes, CSV, JSON, maps, images and more. Some formats
are drawn in full; others show a summary of their contents. Look up your file
type in the [searchable format list](https://ryusui-hiro.github.io/document-svg/formats.html).

## Safety

- Treat uploaded files as untrusted. On a public service, run conversion in a
  separate process with memory and time limits.
- Input size, archive contents and page count are limited by default. Don't
  raise the limits just to push a difficult file through.
- A PDF that needs a password to open is refused.

More in [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html)
and the [security policy](https://github.com/ryusui-hiro/document-svg/blob/main/SECURITY.md).

## Troubleshooting

- **The package installs but won't load.** Check that optional dependencies
  were installed and that Node.js matches your machine's CPU. Copying
  `node_modules` to another system does not work.
- **I want to convert in the browser only.** This package needs Node.js. For
  PDF, Word, Excel and PowerPoint there is a separate
  [WebAssembly build](https://github.com/ryusui-hiro/document-svg/tree/main/bindings/wasm)
  you build yourself.

## Reference

Every function, option and default is listed in the [developer reference](https://ryusui-hiro.github.io/document-svg/reference.html).

## Building from source

For contributors: `npm install && npm run build` in `bindings/node` builds the
native code for the current machine (Rust required). Maintainers publish with
the [release procedure](https://github.com/ryusui-hiro/document-svg/blob/main/docs/PUBLISHING.md).

## License

MIT OR Apache-2.0. See the
[repository](https://github.com/ryusui-hiro/document-svg#license) for the
license texts and third-party notices.
