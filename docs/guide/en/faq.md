# Frequently asked questions

Short answers to the questions people ask first.

Each one links to the guide that explains it in full.

## Does it need the internet or upload my files? {#offline}

No. docsvg runs on your machine, or in the user's browser for the WebAssembly build. There is no account, no API key, no telemetry and no update check, so it works with confidential files and on machines with no network. See [Working offline](installation.md#offline).

## Can I use it in a commercial product? {#license}

Yes. docsvg is dual licensed under MIT or Apache-2.0, at your choice. Both allow commercial use, modification and redistribution. Keep the licence notice with copies you distribute.

## Do I need Microsoft Office, LibreOffice or a CAD program? {#no-office}

No. Every format is read by docsvg's own code. Nothing else is installed or started, and the result is the same on Linux, macOS and Windows.

## Why does the text look slightly different from the original? {#fonts}

The SVG names the fonts the document uses, and the viewer draws the text with the fonts it has. If a font is missing, a similar one is used, so the letters look different and some lines can be a little wider or narrower. The positions come from the document, so the layout holds. See [Fonts](office.md#fonts) for when to outline text instead.

## Can it read scanned documents? {#scans}

It shows them, but it does not read them. A scanned PDF comes out as the page images it contains, and a PNG, JPEG or TIFF scan is traced into gray vector shapes. There is no OCR, so the text in a scan is not searchable. See [Images to vector SVG](images.md).

## Is it safe to show the SVG on my website? {#safe-to-show}

Show it with `<img src="page-0001.svg">`, or as a CSS background. In those forms a browser runs no script and fetches nothing from an SVG. docsvg does not write scripts or external links into its output, but inlining SVG from files other people uploaded is still best avoided. See [Safety when the files come from others](web.md#safety).

## Can I edit the SVG and turn it back into the original format? {#edit-back}

Partly. `docsvg reverse` packages SVG pages into PowerPoint, Word, Excel, PDF and other formats. By default an Office page goes back as a picture, not as editable text and cells; with `--editable` it is rebuilt from the drawing as shapes, text boxes, paragraphs and cells, which is close to the page but not the original file: styles, layouts and formulas are not recovered. draw.io diagrams made with `--embed-drawio-source` come back as editable shapes, and CAD, machining and 3D formats receive the SVG's geometry. See [Writing back with reverse](concepts.md#reverse).

## How faithful is a conversion? {#fidelity}

Each format has a tier. Tier A formats are drawn from their own vector content. Tier B formats, such as raster images and scientific grids, are traced or rendered. Tier C formats are rebuilt from what the file describes, such as the text of an old `.doc`. Tier D formats give a summary only: names and counts, not the content itself. The [format list](https://ryusui-hiro.github.io/document-svg/formats.html) shows the tier of every format, and [How faithful is the result?](concepts.md#tiers) explains them.

## Why are some pages marked for review? {#warnings}

A page has warnings when something on it was approximated, simplified or left out. The report lists them as plain sentences. Show the pages and the sentences to a person; do not match on the wording, which can change. See [Reading conversion reports](reports.md).

## How large a file can it handle? {#limits}

By default an input can be up to 512 MiB, each part inside an archive up to 128 MiB, and a document up to 10,000 pages. Larger inputs fail with an error rather than filling memory or disk. Change the limits with `--max-input-mib`, `--max-entry-mib` and `--max-pages`, or the matching options in the bindings. The report's `largest_page_ir_bytes` helps you size workers.

## Can I convert files in parallel? {#threads}

Yes. In Python, `convert()` and `preview()` release the GIL while they work, so threads run conversions at the same time. In Node.js the functions return promises and run on the libuv thread pool. On the command line, `-j 4` draws up to four PDF pages at once, and separate files can run as separate processes. See [Convert many files](cli.md#batch).

## Which formats work in the browser build? {#browser}

The WebAssembly build converts PDF, Word, Excel and PowerPoint. The other formats need the command line, Python, Node.js or Rust. See [In the browser with WebAssembly](web.md#wasm).

## How do I know which version I have? {#version}

Run `docsvg --version`. In Python, `document_svg.__version__` is the installed version; in Node.js, read it with `require('document-svg/package.json').version`. Every report also has a `version` field: the version that wrote it, which is the one to store with cached pages. The [CHANGELOG](../../../CHANGELOG.md) lists what changed in each release.

## Where do I report a problem? {#report}

Open an issue on [GitHub](https://github.com/ryusui-hiro/document-svg/issues). Attach the file if you can share it, or the `conversion.json` report and a description if you cannot. Report security problems privately, as the [security policy](../../../SECURITY.md) describes.

## Related pages {#related}

- [Installation](installation.md#troubleshooting): What to do when an install fails.
- [How document-svg works](concepts.md): Fidelity, warnings and the safety model.
- [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html): The threat model and the default limits.
- [Support](../../../docs/SUPPORT.md): Where to ask and how to report a problem.
