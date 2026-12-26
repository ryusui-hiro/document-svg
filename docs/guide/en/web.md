# Showing pages in a web page

The pages document-svg writes are ordinary SVG images, so every browser can show them.

This guide covers the three ways to get them onto a screen, how to build a responsive web page from a document's structure instead, and how to do it safely when the documents come from other people.

## Before you begin {#before}

- Pages to show, or a package to convert with: the [command](cli.md), [Python](python.md) or [Node.js](node.md).
- For the browser build only: Rust with the `wasm32-unknown-unknown` target and `wasm-bindgen-cli`, as in [In the browser](#wasm).

Choose where the file is converted:

| Where the file is converted | Formats | Use it when |
|---|---|---|
| Ahead of time, by the command or a build script | All | The documents are known in advance: docs sites, wikis, READMEs. |
| On your server or in Electron's main process | All | Users upload files to your app. |
| In the browser, with WebAssembly | PDF, Word, Excel, PowerPoint | Files must not leave the user's device, or you have no server. |

## Static files {#static}

Convert once and link the pages like any image:

```bash
docsvg handbook.pdf --output public/handbook
```

```html
<figure>
  <img src="/handbook/page-0001.svg" alt="Handbook, page 1" width="595" height="842" loading="lazy">
  <figcaption>Page 1 of the employee handbook</figcaption>
</figure>
```

`width` and `height` from `width_points` and `height_points` in `conversion.json` stop the layout from jumping while pages load. In Markdown (GitHub, GitLab, most wikis), `![Page 1](handbook/page-0001.svg)` works too.

## From your server {#server}

Convert with [Node.js](node.md#express) or [Python](python.md#fastapi), send the SVG text to the page, and show it with a Blob URL:

```javascript
import { createSvgPreviewUrl, revokeSvgPreviewUrl } from 'document-svg/preview-ui'

function showPage(container, svgText, label) {
  const img = new Image()
  img.alt = label
  img.src = createSvgPreviewUrl(svgText)   // checks the SVG first
  img.addEventListener('load', () => img.decode?.(), { once: true })
  container.append(img)
  return () => { img.remove(); revokeSvgPreviewUrl(img.src) }
}
```

In React, the npm package's example [`SvgPreview.tsx`](../../../bindings/node/examples/SvgPreview.tsx) wraps the same calls in a component.

## In the browser with WebAssembly {#wasm}

The browser build converts PDF, Word, Excel and PowerPoint on the user's device, inside a Web Worker. Nothing is uploaded. Try it: [the viewer demo](https://ryusui-hiro.github.io/document-svg/viewer/).

It is served with your site. `docsvg-browser-<version>.tgz` in the [GitHub releases](https://github.com/ryusui-hiro/document-svg/releases) after 2.4.0 has it ready-made, in its `web/` folder. To build it from the repository:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cd bindings/wasm
npm run build:wasm          # writes bindings/wasm/web/pkg/
```

Copy `web/` (in the repository `bindings/wasm/web/`) to your site and use the `<docsvg-viewer>` element:

```html
<script type="module" src="/docsvg/docsvg-viewer.js"></script>
<input type="file" id="file" accept=".pdf,.docx,.xlsx,.pptx">
<docsvg-viewer thumbnails></docsvg-viewer>

<script type="module">
  const viewer = document.querySelector('docsvg-viewer')
  viewer.options = { maxPages: 200 }
  document.getElementById('file').addEventListener('change', (event) => {
    viewer.openFile(event.target.files[0])
  })
</script>
```

The element gives page thumbnails, zoom, fit to width or page, rotation, full screen, keyboard navigation (arrow keys, `+`, `-`, `f`, `r`) and download of the current page. It also accepts files dropped onto it.

- Serve the files over HTTP. Opening them with `file://` does not work, because browsers block module workers and WebAssembly there.
- With a Content-Security-Policy, allow `'wasm-unsafe-eval'` for scripts and `'self'` for workers.
- The browser limits are lower than elsewhere: 64 MiB per file (at most 256 MiB), 1,000 pages.

## A responsive page from the document's structure {#responsive}

The pages above are pictures of the document. `docsvg web` builds a web page instead: native HTML headings, paragraphs, lists, links and figures, and a style sheet that is one column on a phone and takes the source's columns where they fit.

```bash
docsvg web launch.pptx --output site/launch --widths 375,1280
docsvg web flyer.pdf --page 1 --behavior behavior.json --output site/flyer
```

The folder holds `index.html`, `styles.css`, `assets/` and `web.json`:

| Part | What it has |
|---|---|
| `index.html` | One `<h1>`, headings that do not skip levels, `<a href>` links with their text, `<img alt>` figures, `lang` and a viewport. No script. |
| `styles.css` | Mobile-first grid rows that split into columns from a `min-width` media query between the widths, `max-width: 100%` pictures, `clamp()` text sizes. Nothing positioned out of the flow. |
| `assets/` | Each photo, logo or drawing as an SVG cut from the page, keeping its transforms, clip paths, masks and patterns; an embedded raster as it was. |
| `web.json` | The scene manifest (every text, shape, colour, picture and link, with its box and how sure it is), the page structure, the behaviour it was given, asset dependencies, fonts, source references, components used, what is unresolved, the layout at each width and a check of the code. Schema: [`schemas/web-page-1.0.schema.json`](../../../schemas/web-page-1.0.schema.json). |

The appearance cannot say what a button does, so a button-like shape with no link in the document stays text, `data-behavior="unimplemented"`, and is listed under `page.unimplemented`. Give its behaviour in a separate file:

```json
{
  "actions": [
    {"target": "Pre-order now", "type": "form", "action": "https://example.com/preorder",
     "fields": [{"name": "email", "label": "Email address", "type": "email", "required": true}]},
    {"target": "Watch the demo", "type": "link", "href": "https://example.com/demo"}
  ],
  "alt": [{"target": "Logo", "alt": "Aurora"}]
}
```

`target` is the part's text, its source name (such as the PowerPoint shape name) or its id in `web.json`. `type` is `link`, `form` (a form that submits without script) or `button` (a `<button data-event>` your code binds). Links come from the document's own hyperlinks (PowerPoint run and shape links, PDF link annotations) and from addresses in the text. Only `http`, `https`, `mailto` and `tel` become links; nothing is fetched or run.

From Rust, `document_svg::web::generate` does the same; `build` and `render` take any `WebAdapter`, and the [MCP server](ai.md) offers it as `web_page`.

## Checking a page written by someone else {#model-comparison}

`docsvg web validate` checks any HTML written for the page, by hand or by a model, against its `web.json`: text, numbers, links and figures kept, native named headings and links, no script, nothing positioned out of the flow, no fixed width past the narrowest viewport, no button without a behaviour.

```bash
docsvg web validate candidate/ --project site/launch/web.json --json
```

This is how to compare a screenshot-only prompt with one given the picture, `web.json` and `assets/`: same model, same task, one run each per document, then `validate` and a look in a browser at each width. Compare lost elements and text (`text_coverage`, `missing-*`), whether it reflows (`absolute-position`, `fixed-width`), how editable it is (native elements versus one picture) and the cost of each run. It calls a paid model, so it is never part of CI; the tests use a fake adapter (`FakeGenerationAdapter`) instead.

## Safety when the files come from others {#safety}

An SVG can contain scripts and links. document-svg never writes them, but the rules below keep you safe even if a page is swapped for a hostile one on the way:

1. Show pages with `<img>` (or a Blob URL in one). An image never runs scripts or loads anything. Never put SVG text into `innerHTML`, `dangerouslySetInnerHTML` or `v-html`.
2. Serve stored pages as `image/svg+xml` with `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'` and `X-Content-Type-Options: nosniff`, ideally from a separate domain.
3. Lower the input limits for uploads (`maxInputBytes`, `maxPages`, `maxTotalSvgBytes`), and convert in a worker pool of fixed size.
4. Show the warnings. When `needsReview` is true, tell the reader the preview is not exact.

More on the threat model: [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html).

## Pitfalls {#pitfalls}

> [!WARNING]
> **Never put SVG text into the page.** `innerHTML`, `dangerouslySetInnerHTML` and `v-html` would run anything a swapped page contains. Use `<img>`, as in [Safety](#safety).

> [!WARNING]
> **The browser build does not work from `file://`.** Browsers block module workers and WebAssembly there; serve the files over HTTP.

> [!WARNING]
> **A Content-Security-Policy must allow WebAssembly.** Allow `'wasm-unsafe-eval'` for scripts and `'self'` for workers, or the viewer cannot start.

> [!WARNING]
> **The browser limits are lower.** 64 MiB per file (at most 256 MiB) and 1,000 pages. Convert larger files on a server.

> [!WARNING]
> **A generated page is a starting point, not the document.** Positions, text widths and heading levels are estimated; read `web.json` for what is estimated, missing or unimplemented, and look at the page at each width before publishing it.

## Related pages {#related}

- [Node.js](node.md#express): An upload preview with Express.
- [Python](python.md#fastapi): An upload preview API with FastAPI.
- [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html): The threat model and what document-svg cannot promise.
- [The viewer demo](https://ryusui-hiro.github.io/document-svg/viewer/): The browser build, running on this site.
- [Schema of web.json](../../../schemas/web-page-1.0.schema.json): The scene manifest, page structure and behaviour specification of `docsvg web`.
