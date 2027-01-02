# Features at a glance

document-svg reads a file and draws each of its pages as an SVG image.

This page lists what goes in, what comes out, and what you can build with it, so you can tell in a few minutes whether it fits your job.

## At a glance {#glance}

| You have | You get | Typical use |
|---|---|---|
| A PDF, Word, Excel or PowerPoint file | One SVG per page, slide or sheet, plus a report | Previews in a web app, document review, archiving |
| A diagram (draw.io, BPMN, Graphviz, Mermaid, Visio) | The diagram as SVG, text kept as text | Documentation, wikis, AI prompts |
| A CAD, PCB, 3D or mesh file | A drawing or wireframe view | Previews for people without CAD software |
| A data file (CSV, YAML, JSON, Jupyter, genomics, GIS) | Readable tables, trees or maps | Review and reports |
| A picture (PNG, JPEG, TIFF, scans) | Vector outlines that keep the shading | Logos, line art, scans you want to zoom |
| SVG pages | PowerPoint, Word, Excel, PDF, draw.io, CAD, PNG and more | Handing results back to people who use those apps |

Everything runs on your machine or your own server. Nothing is uploaded and no account is needed.

## Formats it reads {#formats}

269 formats, recognized by 577 file extensions. They fall into seven groups:

| Group | Formats | Examples |
|---|---|---|
| Office and documents | 55 | `.pdf`, `.docx`, `.xlsx`, `.pptx`, `.doc`, `.ppt`, `.odt`, `.rtf`, `.epub`, `.eml`, `.msg`, `.html`, `.md` |
| Diagrams | 14 | `.drawio`, `.bpmn`, `.cmmn`, `.dot`, `.mmd`, `.puml`, `.d2`, `.excalidraw`, `.vsdx`, `.graphml` |
| CAD, CAM and 3D | 40 | `.dxf`, `.dwg`, `.step`, `.iges`, `.ifc`, `.stl`, `.3mf`, `.gltf`, `.gbr`, `.kicad_pcb`, `.gcode` |
| Simulation and CAE | 20 | `.vtk`, `.msh`, `.su2`, `.inp`, `.bdf`, `.k`, OpenFOAM cases |
| Data and math | 131 | `.csv`, `.yaml`, `.toml`, `.ipynb`, `.sqlite`, `.geojson`, `.gpkg`, `.vcf`, `.fasta`, `.tex`, MathML |
| Raster images | 8 | `.png`, `.jpg`, `.tif`, `.jp2`, `.dcm` (DICOM), Netpbm |
| Windows metafile | 1 | `.emf` |

Three guides go into the groups people use most: [PDF and Office documents](office.md), [Diagrams](diagrams.md) and [CAD, PCB and 3D](cad.md).

Run `docsvg formats` to list them all, or `docsvg formats pdf --details` for the notes on one format. The [format list](https://ryusui-hiro.github.io/document-svg/formats.html) has the same information with search.

Each format has a tier that says how close the result is to the original:

| Tier | Meaning | Examples |
|---|---|---|
| A, drawn | Drawn from the file's own geometry and text | PDF, OOXML, draw.io, DXF, STEP |
| B, traced | A picture turned into vector outlines | PNG, JPEG, Netpbm |
| C, rebuilt | Rebuilt from a simpler structure, so layout is approximate | `.doc`, `.ppt` |
| D, summary only | Names, counts or header details, not the content itself | `.idml`, `.accdb`, `.3dm`, `.dwg` newer than R12 |

## What comes out {#output}

For each input you get a folder:

```text
out/
├── page-0001.svg
├── page-0002.svg
└── conversion.json
```

- **Self-contained SVG.** Images and gradients are inside the file; text names ordinary font families. The SVG has no scripts, event handlers or outside references, so it is safe to show.
- **Text stays text.** You can search and select it, and a screen reader can read it (text in the fonts embedded in a PDF or Word file can be outlined instead with `--outline-embedded-pdf-text`).
- **An honest report.** `conversion.json` lists, per page, what was approximated or skipped. See [Reading conversion reports](reports.md).
- **Stable output.** The same input, options and version give the same bytes, so the pages diff well in Git.
- **Smaller files on request.** `--svgz` writes gzip-compressed pages, and `--no-metadata` drops the provenance block.

## Going back {#reverse}

`docsvg reverse` packages SVG pages as another file. The output name picks the format:

| Output | Formats |
|---|---|
| Office | `.pptx`, `.docx`, `.xlsx` (and their template and macro-enabled variants), `.pdf` |
| Diagrams | `.drawio`, `.dot`, `.mmd` |
| CAD and 3D | `.dxf`, `.step`, `.iges`, `.stl`, `.obj`, `.ply`, `.3mf`, `.gcode`, Gerber, HP-GL, Excellon |
| Simulation | `.msh`, `.vtk` |
| Data | `.csv`, `.md`, `.html`, `.tex`, chart JSON |
| Images and code | `.png`, `.jpg`, `.webp`, `.gif`, `.bmp`, React, Vue, Svelte, data URI |

Office files get each page as a vector picture; the original text boxes, tables and formulas are not rebuilt. A draw.io diagram converted with `--embed-drawio-source` comes back as editable shapes. `--editable` rebuilds PowerPoint, Word, Excel and draw.io output from the drawing as shapes, text, paragraphs, cells and connectors, and lists what stayed a picture ([details](cli.md#reverse-editable)).

## Tidying SVG {#transform}

`docsvg transform` works on any SVG, not only its own output:

| Option | Effect |
|---|---|
| `--minify` | Removes comments and spaces |
| `--precision N` | Rounds coordinates to N decimals |
| `--remove-metadata` | Drops `<metadata>`, `<desc>` and `data-*` |
| `--monochrome "#111827"` | One colour for every fill and stroke |
| `--responsive` | Removes the fixed size so CSS can scale it |
| `--clean-paths`, `--strip-empty-groups` | Removes dead path segments and empty groups |

A name ending in `.svgz` writes compressed output, and an `.svgz` input is read directly.

## Pictures to vectors {#tracing}

PNG, JPEG, TIFF and other images are traced into smooth outlines with several gray levels (`--raster-tones`, 1–16, default 8). A scan or line drawing stays sharp when you zoom in. See [Images to SVG](images.md).

## Where you can use it {#where}

| Where | How | Guide |
|---|---|---|
| Terminal and scripts | `docsvg` command | [Command line](cli.md) |
| Python apps, notebooks, APIs | `pip install document-svg` | [Python](python.md) |
| Node.js, Electron, build tools | `npm install document-svg` | [Node.js](node.md) |
| Rust programs | `cargo add document-svg` | [Rust](rust.md) |
| A web page, without a server | WebAssembly viewer | [Web pages](web.md) |
| Pull requests and CI | GitHub Action | [CI](ci.md) |
| Prompts for generative AI | Converted pages as text examples | [AI prompts](ai.md) |

## Asking a runtime what it can do {#runtime-capabilities}

Each place you call document-svg from can say what it supports, so a program can choose without trying. The answer is the same table everywhere, with keys in that language's style:

| Where | Ask with |
|---|---|
| Terminal | `docsvg capabilities` (summary) or `docsvg capabilities --json`; `--runtime node`, `python`, `wasm` or `mcp` prints another runtime's table |
| AI agents | the `capabilities` tool of `docsvg mcp` |
| Python | `document_svg.capabilities()` |
| Node.js | `capabilities()` |
| Rust | `document_svg::capabilities(Runtime::Native)` |
| Browser | `capabilities()` from the WebAssembly module |

The table lists operations, input and output formats, limits and error codes. Every entry has one of five levels: **supported**, **approximate** (works, but the result is an estimate and the reasons say where), **optional** (behind an option that is off by default), **unsupported** (with the reason and the runtimes that do offer it) and **unverified** (not checked; treat it as unsupported). For each input format it says separately whether the file converts, whether text comes with positions, and whether the source application's structure survives. For each output format it says whether the result is a picture and whether it can be editable shapes.

Some things differ by runtime:

- **From memory.** Node.js, Python, Rust and the browser convert PDF, Word, Excel, PowerPoint and Flat OPC from bytes without temporary files (`convertBytes`, `convert_bytes`, `convert_document`). Other formats need a path and are refused from memory with the `unsupported_input` code.
- **Text positions.** Ask for them with `textSpans` or `text_spans`. From memory they come from the converter; from `preview` they are estimated from the finished SVG. The result's `provenance` says which.
- **The browser.** The WebAssembly build converts from memory only and cannot check, render or compare SVG, write prompts, play media, read the library, make fabrication parts, write robot maps or bind observations to drawings. Its table marks these unsupported and names the runtimes that can.
- **Checks and prompts.** `checkSvg`, `renderSvg`, `svgSimilarity` and `prompt` in Node.js, and `check_svg`, `render_svg`, `svg_similarity` and `prompt` in Python, return the same results as `docsvg check`, `render`, `similarity` and `prompt`, as values.

Errors keep their types, and each also has a stable code such as `unsupported_input` or `limit_exceeded`, the same in every runtime. A result cut short by a limit on optional data, such as text spans or prompt pages, says `partial` rather than failing. The schema is `schemas/sdk-capabilities.schema.json`, and `tests/fixtures/sdk-capabilities/contract.json` is the contract the tests of every runtime check.

## What it does not do {#limits}

- It does not run anything inside a file: macros, scripts, form actions and links stay inert.
- It does not fetch anything: external images, fonts and includes are skipped, with a warning.
- It does not edit documents or rebuild Office structure on the way back.
- Layout follows the file's own geometry but is not pixel-perfect for every feature. The report says where it differs.
- Size and page limits refuse oversized files, but do not cap memory, so give the process a memory limit for files you do not trust: 512 MiB input, 128 MiB per expanded part and 10,000 pages by default. See [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html).

## Related pages {#related}

- [Installation](installation.md): Install the package for the place you will call it from.
- [Quickstart](quickstart.md): Convert your first file in five minutes.
- [Supported formats](https://ryusui-hiro.github.io/document-svg/formats.html): Every format and its rating, with search.
- [How document-svg works](concepts.md): What a conversion keeps and what it approximates.
