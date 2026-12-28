# Browser WebAssembly viewer

This package runs PDF, DOCX, XLSX, and PPTX conversion locally in a browser.
It uses the Rust `document-svg` parsers to emit one SVG per page, without
pdf.js, a conversion server, or document uploads. Conversion runs synchronously
inside a dedicated Web Worker so the application UI remains responsive.

## Get the package

Every GitHub release after 2.4.0 has it as `docsvg-browser-VERSION.tgz`, built
and tried by the release workflow. `npm install URL-OF-THE-FILE` adds it as
`document-svg-browser`.

In Node.js, on systems without a native `document-svg` build, import
`convertBytes` from `document-svg-browser/node`. It takes and returns what
`convertBytes()` of the native package does, for the formats listed under
[Conversion scope](#conversion-scope), and blocks the event loop meanwhile.

## Build the browser package

Install the WebAssembly Rust target and matching `wasm-bindgen` command once:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

Then build the generated WebAssembly glue and binary:

```sh
cd bindings/wasm
npm run build:wasm
```

The output is written to `bindings/wasm/web/pkg/`. The generated files are
build artifacts and are not checked in.
When deploying a changed viewer build behind a long-lived static cache, bump
the `browser-viewer-*` query suffixes in the static example, viewer, and worker
asset URLs.

## Run the static example

From the repository root, serve the files over HTTP:

```sh
python3 -m http.server 4173
```

Open <http://localhost:4173/examples/static-viewer/> and choose or drop a PDF,
DOCX, XLSX, or PPTX document. The app fetches its own JavaScript and WASM files
from the static host. It sends the selected document nowhere. `file://` opening
is not supported because browsers restrict module workers and WebAssembly file
loading there.

For a site hosted under a static prefix such as GitHub Pages, serve the full
`examples/static-viewer/` and `bindings/wasm/web/` directories from the same
origin. No API, server runtime, or document storage is required.

## Use the Web Component

```html
<script type="module" src="/bindings/wasm/web/docsvg-viewer.js"></script>
<docsvg-viewer thumbnails></docsvg-viewer>
```

The component provides file selection and drag-and-drop, page navigation,
thumbnails, zoom, fit-to-width and fit-to-page, 90-degree rotation, full-screen
viewing, lazy SVG image loading, warning display, and current-page SVG download.
Arrow/Page Up/Page Down keys navigate pages, `+` and `-` zoom, `f` fits width,
and `r` rotates. SVG pages are shown through Blob URLs in `<img>`
elements; the component does not inject document SVG into the application DOM.
It revokes URLs as pages leave the nearby viewport and when the document is
replaced or the component is removed.

The `<docsvg-viewer>` element accepts an optional `options` property matching
[`web/index.d.ts`](web/index.d.ts). Defaults cap the source at 64 MiB, an
expanded ZIP entry at 32 MiB, SVG output at 128 MiB, text geometry at 50,000
spans/8 MiB, and the document at 1,000 pages. Hard limits prevent callers from
raising those browser bounds without limit. PDF parallelism is disabled for
the browser build.

## Host the files under a path of your own

`examples/static-host/` embeds the viewer from a configurable location and
logs its events. Tell the viewer where its files are with attributes or the
`assets` property:

```html
<docsvg-viewer base-path="/static/docsvg/web/"></docsvg-viewer>
<!-- or worker-url="…/docsvg-worker.js" wasm-url="…/document_svg_wasm_bg.wasm" -->
```

The worker must be same-origin. Serve `.wasm` as `application/wasm` and `.js`
as `text/javascript`. A Content Security Policy needs `script-src 'self'
'wasm-unsafe-eval'`, `worker-src 'self'` and `img-src blob:`; the example's
`<meta>` policy is a working starting point.

## Host events

The viewer dispatches these events; they bubble out of the shadow root and are
typed in `DocSvgViewerEventMap`:

| Event | When | `detail` |
|---|---|---|
| `docsvg-ready` | the worker loaded a module of the right version | `source`, `versions` |
| `docsvg-page` | a page is shown | `number`, `widthPoints`, `heightPoints`, `warnings`, `textSpanCount` |
| `docsvg-done` | the document is finished | `report` |
| `docsvg-error` | it failed | `code`, `message`, `pagesShown` |
| `docsvg-replace` | another document replaced it | `previous`, `source`, `cancelled` |
| `docsvg-close` | `close()` was called or the element was removed | `reason`, `cancelled` |

`code` is one of the error codes every runtime shares, such as
`unsupported_input`, `limit_exceeded`, `callback_failed` or
`version_mismatch`. The worker compares the version of the JavaScript glue
(`BROWSER_PACKAGE_VERSION`) with the module's `build_info()` and refuses a
module or core of another version, which is what a stale cache serves.

## Entry points

`web/index.js` (the package's `.` export) is the browser entry. It loads no
native addon or Node.js module and exports `DocSvgViewer`, `errorCode`,
`normalizeKeys`, `checkVersions`, `BROWSER_PACKAGE_VERSION` and
`BROWSER_SOURCE_FORMATS`. The generated module exports `convert_document`,
`capabilities()` (what the browser can do, and for the rest, why not and which
runtime can), `build_info()`, `transform_svg()` and the annotation functions
(`index_document`, `validate_annotations`, `resolve_annotations`, `hit_test`,
`map_point`, `render_annotation_overlay`, `reanchor_annotations`,
`export_annotations`, `merge_annotation_candidates`) and the inspection
recipe functions (`validate_recipe`, `plan_recipe`, `dry_run_recipe`,
`apply_recipe`, `replay_recipe`, `export_recipe`, `recipe_metrics`). The package stays
`private`: publishing it needs a maintainer decision.

## Preview a visual spec

`compose_visual_spec(specJson, options)` checks, lays out and draws a
[visual spec](../../docs/guide/en/compose.md) as SVG with its sidecar (ids,
relations, connector ends, data), in the Worker or on the page, without files
or network access. Pictures must be `data:` URIs. `options.changes` is a JSON
array of edits applied first. A spec with errors returns `ok: false` with its
diagnostics. PNG, PDF and PPTX are listed in `capabilities` as native-only:
`docsvg compose` writes them. `visual_spec_schema()` returns the JSON Schema.

## Work in a visual workspace

`workspace_apply(workspaceJson, callJson)` applies one call
(`{expected_revision, units, actor, ops}`) to a
[visual workspace](../../docs/guide/en/workspace.md), as `docsvg workspace
apply` does: a person's edit in the page is a call with `actor: "manual"`, and a
call made on an older revision returns `ok: false` with the conflict instead of
overwriting it. `workspace_query` answers geometry queries with their
exactness, `workspace_render` returns the SVG (optionally cropped) with the
element list and the task report, `workspace_replay` checks the log, and
`workspace_schema()` returns the JSON Schema. PNG is drawn by the native
renderer only.

## Conversion scope

The browser build supports PDF, DOCX, XLSX, PPTX, the macro-enabled and
template OOXML variants that share those parsers, and Flat OPC single-XML
Office files (`sourceFormat: 'flat-opc'`). Encrypted documents are rejected. Macros,
external relationships, and remote resources are not executed or fetched.
Rendering warnings remain visible in the viewer. Word pagination and some PDF
or Office effects are approximations as described in the root
[`docs/SUPPORT.md`](../../docs/SUPPORT.md).

The browser build does not decode JPEG 2000 (`JPXDecode`) images. It keeps the
original image stream in the SVG and reports a page warning; browsers without
JPEG 2000 image support may show that image as missing. Native Node.js and CLI
builds retain the existing JPEG 2000 decoder.

SVG is the display format, with a transparent text-position layer for text
selection and document search. Search highlights a matching text run and may
cover the whole run when only part of it matched. Text geometry follows the
converter's text runs and may be approximate when source effects or line layout
differ. Outlined PDF text and text omitted by the source parser are not
searchable. Annotations, printing, and in-document links are not implemented
in this viewer.
