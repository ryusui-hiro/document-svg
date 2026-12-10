# Showing pages in a web page

The pages document-svg writes are ordinary SVG images, so every browser can show them.

This guide covers the three ways to get them onto a screen, and how to do it safely when the documents come from other people.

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

It is built from the repository and served with your site:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.128 --locked
cd bindings/wasm
npm run build:wasm          # writes bindings/wasm/web/pkg/
```

Copy `bindings/wasm/web/` to your site and use the `<docsvg-viewer>` element:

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

## Related pages {#related}

- [Node.js](node.md#express): An upload preview with Express.
- [Python](python.md#fastapi): An upload preview API with FastAPI.
- [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html): The threat model and what document-svg cannot promise.
- [The viewer demo](https://ryusui-hiro.github.io/document-svg/viewer/): The browser build, running on this site.
