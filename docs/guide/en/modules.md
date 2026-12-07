# Module map

Every top-level entry of `src/`, what it is for and where to start reading it, grouped by the part of a conversion it belongs to.

## Before you begin {#before}

- [Architecture](architecture.md) read first: this page names the code behind each box of its diagrams.
- A clone of the repository, so the paths below open in your editor.
- `cargo doc --open` if you want the public API as rustdoc next to this page.

## The tree at a glance {#overview}

```text
src/
├── lib.rs  main.rs  convert.rs  error.rs     entry points, detection, dispatch, errors
├── ir.rs  svg.rs  svg/  svgz.rs              the page model and the SVG writer and reader
├── pdf.rs  pdf/  pdf_base14.rs               PDF
├── ooxml/  document/  drawio/  diagram/       Office, ~200 document and data formats, diagrams
├── cad/  geospatial/  metafile/               CAD, CAM, 3D, simulation, GIS, EMF and WMF
├── chart/  table/  math/  qr/                 shared renderers: charts, tables, formulas, codes
├── vectorize/  jpeg2000.rs  local_resource.rs raster tracing and shared helpers
└── transform/  reverse.rs  code/              after conversion: tidy, go back, generate code
```

Each reader lives in the folder of its family and exposes one `convert` function that [Contributing a format](contributing-format.md#entry) walks through.

## Entry points {#entry}

| Path | What it is for | Start reading at |
|---|---|---|
| `src/lib.rs` | The public API: what Rust callers and the bindings can use | the `pub use` lines |
| `src/main.rs` | The `docsvg` command line: arguments, subcommands, exit codes | the `Cli` struct |
| `src/convert.rs` | `ConvertOptions`, `SourceFormat::detect`, the dispatch from format to reader, `PageSink`, `convert_path`, `convert_bytes`, `read_limited_file` | `convert_path` |
| `src/error.rs` | `Error` and the message prefix each variant prints | `impl Display for Error` |

## The page model and SVG {#model}

| Path | What it is for | Start reading at |
|---|---|---|
| `src/ir.rs` | `Page`, `Node`, `Paint`, `Stroke` and the rest of the model every reader builds | `pub struct Page` |
| `src/svg.rs` | `write_page` and `SvgOptions`: the only place SVG text is written | `pub fn write_page` |
| `src/svg/` | Reading SVG back (`reader.rs`), colours and geometry, for `reverse` and `transform` | `reader.rs` |
| `src/svgz.rs` | Gzip-compressed `.svgz` in and out | `encoder` |

## Readers {#readers}

| Path | What it reads |
|---|---|
| `src/pdf.rs`, `src/pdf/`, `src/pdf_base14.rs` | PDF: content streams, fonts, images, annotations; the widths of the 14 standard fonts |
| `src/ooxml/` | PowerPoint, Excel and Word, including legacy `.xls` and binary `.xlsb`; the ZIP package reader `package.rs` |
| `src/document/` | About 200 smaller formats: HTML, EPUB, data and config files, BPMN, scientific and medical formats |
| `src/drawio/` | draw.io diagrams, their shapes, labels, edges and stencils |
| `src/diagram/` | Graphviz DOT, Mermaid, D2, PlantUML and Excalidraw, with a layered layout |
| `src/cad/` | DXF, DWG, STEP, IGES, IFC, meshes, PCB, G-code and simulation formats, and CAD output for `reverse` |
| `src/geospatial/` | GeoJSON, Shapefile, GeoPackage, KML, GPX and other GIS formats; the bounded XML tree `xml_tree.rs` |
| `src/metafile/` | Windows EMF and WMF |
| `src/chart/`, `src/table/`, `src/math/`, `src/qr/` | Shared renderers for charts, paginated tables, LaTeX formulas, and QR codes and barcodes |
| `src/vectorize/` | Tracing PNG, JPEG and other raster images into vector paths |
| `src/jpeg2000.rs` | Reading the header of a JPEG 2000 image, within limits |
| `src/local_resource.rs` | Resolving a file that an input refers to relative to itself, without leaving its folder |

> [!TIP]
> To find the reader for an extension, search `src/convert.rs` for it in quotes, for example `"dxf" =>`. The arm of the `match format` in `convert_path_into` then names the reader's module.

## After conversion {#after}

| Path | What it is for |
|---|---|
| `src/transform/` | `transform_svg`: minify, round numbers, recolour, make responsive; `docsvg transform` also reads and writes SVGZ through `src/svgz.rs` |
| `src/reverse.rs` | `svg_to_document`: SVG pages into Office, PDF, draw.io, images and, through `src/cad/`, CAD and 3D files |
| `src/code/` | SVG into React (JSX or TSX), Vue, Svelte and HTML code, or a data URI |

## Outside src/ {#outside}

| Path | What it is for |
|---|---|
| `bindings/python`, `bindings/node`, `bindings/wasm` | Thin bindings that translate options, reports and errors and call the same Rust functions |
| `tests/*.rs` | Rust integration tests, for example `conversion.rs`, `reverse.rs` and `visual_verification.rs` |
| `tests/test_*.py` | Checks for the scripts, the site, the samples and releases |
| `scripts/` | Building samples, the site and the diagrams, installers and release checks |
| `site/assets/data/formats.json` | The format list that `docsvg formats`, the site and the tests read |

## Where to look when… {#where}

| You want to change | Look in |
|---|---|
| Which reader a file goes to | `SourceFormat::detect` in `src/convert.rs` |
| What one format draws or warns about | Its reader in `src/<family>/` and its entry in `formats.json` |
| How every page's SVG is written | `src/svg.rs` |
| A limit's default | `ConvertOptions` in `src/convert.rs`; the reader's `MAX_*` constants for its own caps |
| A command-line option | `src/main.rs`, then the developer reference in `content.json` |
| An option in Python or Node.js | `bindings/python/src/lib.rs` or `bindings/node/src/lib.rs`, and their type definitions |
| What `reverse` writes | `src/reverse.rs`, and `src/cad/` for CAD and 3D targets |

## Pitfalls {#pitfalls}

> [!WARNING]
> **`src/document/` is not one module.** Each file is a reader of its own; read the one for your format, not the folder.

> [!WARNING]
> **A private module is not public API.** `convert`, `drawio`, `ooxml`, `pdf` and `reverse` are private in `src/lib.rs`; only what `lib.rs` re-exports is stable for callers and bindings.

> [!WARNING]
> **Keep this page complete.** `tests/test_site.py` fails when an entry of `src/` is missing from this page in any language.

## Related pages {#related}

- [Inside document-svg](internals.md): Setting up, the checks CI runs, bindings and releases.
- [Architecture](architecture.md): How a conversion flows through these modules.
- [Contributing a format](contributing-format.md): Adding a reader, step by step.
- [Reference](https://ryusui-hiro.github.io/document-svg/reference.html): The public API, for callers.
