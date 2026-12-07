# Inside document-svg

This page is for people who work on document-svg itself: fixing a reader, adding a format or changing the SVG writer.

It explains how a file becomes SVG, where each part lives in the repository, and how to check a change the way CI does.

## Before you begin {#before}

- A clone of the repository, Rust 1.89 or newer (stable) and Python 3 for the site and sample scripts.
- [How document-svg works](concepts.md) read first, for the ideas; this page is about the code.
- For `./scripts/check-local.sh --all` only: the `wasm32-unknown-unknown` target, Node.js, and maturin with pytest.

## The path of one file {#pipeline}

```text
input file
  │  SourceFormat::detect           file name first, then the contents
  ▼
reader (src/<family>/<format>.rs)   bounded parse, nothing executed or fetched
  │  sink.consume(Page)             one page at a time
  ▼
PageConsumer
  ├─ PageSink        writes page-NNNN.svg and collects a PageReport   (convert_path)
  └─ BytePageSink    hands each SvgPage to your callback              (convert_bytes, WASM)
  │  svg::write_page(&Page, writer, SvgOptions)
  ▼
page-0001.svg … + conversion.json
```

[Architecture](architecture.md) draws the same path as a diagram, with the way back through `transform` and `reverse`.

Three properties hold everywhere and are worth keeping:

- **Streaming.** A reader hands over each page as soon as it is drawn. The writer serializes it and drops it, so memory follows the largest page, not the whole document.
- **Bounded.** Every read has a size limit (`max_input_bytes`, `max_zip_entry_bytes`, `max_xml_events`, `max_pages` and per-format caps). Exceeding one is an `Error::LimitExceeded`, never a crash or a huge allocation.
- **Inert.** Readers never run macros or scripts, follow links, load external entities or fetch URLs. What they cannot draw becomes a warning on the page.

## Repository map {#map}

| Path | What is there |
|---|---|
| `src/convert.rs` | `ConvertOptions`, `SourceFormat::detect`, the dispatch from format to reader, `PageSink`, `convert_path`, `convert_bytes`, `read_limited_file` |
| `src/ir.rs` | The page model every reader produces: `Page`, `Node`, `Paint`, `Stroke`, `ClipPath`, `MaskDefinition` |
| `src/svg.rs`, `src/svg/` | `write_page` and `SvgOptions`: IR to SVG text; the SVG reader used by `reverse` |
| `src/pdf.rs`, `src/pdf/` | The PDF reader (content streams, fonts, images, annotations) |
| `src/ooxml/` | PPTX, XLSX, DOCX and the legacy binary Office readers |
| `src/document/` | About 200 smaller document and data formats (BPMN, TOML, Jupyter, genomics, ...) |
| `src/diagram/`, `src/drawio/` | Graph layouts and draw.io |
| `src/cad/` | DXF, DWG, STEP, IGES, IFC, Gerber, G-code, meshes and simulation formats |
| `src/geospatial/`, `src/chart/`, `src/table/`, `src/math/` | GIS, charts, the shared paginated table renderer, math |
| `src/vectorize/` | Raster tracing (`vectorize_tones_with_options`) |
| `src/reverse.rs` | `svg_to_document`: SVG pages to Office, CAD, images and code |
| `src/transform/` | `transform_svg`: minify, round, recolour |
| `src/main.rs` | The `docsvg` command line |
| `bindings/python`, `bindings/node`, `bindings/wasm` | Thin bindings. They translate options, reports and errors and call the same Rust functions. |
| `site/assets/data/formats.json` | The format list. `docsvg formats` reads it at build time and the site renders it, so edit it when a format changes. |
| `scripts/make_samples.py` | Builds every file in `samples/` and converts it |
| `scripts/build-site.py` | Builds the site from `content.json`, `formats.json` and `docs/guide/` |
| `tests/` | Rust integration tests (`*.rs`) and Python checks for scripts, site and releases (`test_*.py`) |

[docs/ARCHITECTURE.md](../../../docs/ARCHITECTURE.md) describes each reader's limits and what it leaves out, format by format.

## The page model {#ir}

A reader's only job is to build `Page` values:

```rust
pub struct Page {
    pub number: usize,
    pub width: f64,                 // points
    pub height: f64,                // points
    pub source_format: String,
    pub title: String,
    pub description: String,
    pub embedded_source: Option<String>,  // kept for an editable round trip (draw.io)
    pub nodes: Vec<Node>,
    pub clips: Vec<ClipPath>,
    pub masks: Vec<MaskDefinition>,
    // … patterns, warnings
}

pub enum Node {
    Path  { id, d, fill_rule, fill: Paint, stroke: Stroke, transform, clip_id, meta },
    Text  { id, x, y, runs: Vec<TextRun>, anchor, transform, opacity, stroke, clip_id, meta },
    Image { id, href, x, y, width, height, transform, opacity, clip_id, meta },
    Group { id, nodes: Vec<Node>, transform, opacity, clip_id, meta },
}
```

- Coordinates are points (1/72 inch). `transform` is the same six-number affine matrix SVG uses.
- `d` is SVG path data in page coordinates.
- `Text` keeps real text in `TextRun`s with font, size, weight and colour. PDF text can also carry each glyph's x position, so selection lines up.
- `Image.href` is a data URI. Readers check the image's size and pixel count before embedding it.
- `page.warn("…")` records a warning on the page. It ends up in the report.

## Adding a format {#new-format}

Most new formats are small. A Java `.properties` reader, `src/document/properties.rs`, is a good one to copy. [Contributing a format](contributing-format.md) walks through it line by line.

1. **Write the reader.** Add `src/<family>/<name>.rs` with an entry point like this:

   ```rust
   pub(crate) fn convert(
       path: &Path,
       options: &ConvertOptions,
       sink: &mut dyn PageConsumer,
   ) -> Result<Vec<String>> {
       let bytes = read_limited_file(path, options.max_input_bytes.min(MAX_BYTES), "Example input")?;
       // parse with explicit limits, build Page values, call sink.consume(page) for each
       Ok(warnings)
   }
   ```

   Return document-level warnings; add page-level ones with `page.warn`. Return `Error::InvalidInput` for a file that is not the format, and `Error::LimitExceeded` when a limit is hit.
2. **Detect it.** Add a `SourceFormat` variant and teach `SourceFormat::detect` the extension. If the extension is shared with another format (`.dat`, `.xml`, `.sch`), check the contents instead.
3. **Dispatch it.** Add the arm to the `match format` in `convert_path` (and to the byte path if it should work in the browser).
4. **List it.** Add an entry to `site/assets/data/formats.json` with its extensions, tier and a note in English, Japanese and Chinese, and a row in `docs/FORMATS.md`.
5. **Give it a sample.** Add a `build_<name>` function to `scripts/make_samples.py` that writes a small synthetic file, so the site can show it. Never commit someone else's file as a sample.
6. **Test it.** Add a test in `tests/` that converts a tiny input and checks the page count, a piece of the SVG and the warnings. Add one that feeds a broken or oversized input and expects an error.

## Rules for readers {#reader-rules}

- Read through `read_limited_file` or a bounded reader; never `std::fs::read` an input.
- Parse XML with DTDs disabled; never resolve external entities.
- Open ZIP parts one at a time with `max_zip_entry_bytes`; never extract to disk.
- Cap recursion depth, item counts and output size, and say in a warning what was cut.
- Keep output deterministic: no hash-map iteration order, timestamps or random IDs in the SVG.
- Prefer a warning and a partial page over failing the whole document. Fail only when there is nothing useful to draw.

## Checking a change {#checks}

The same checks run in CI (`.github/workflows/publication-check.yml`). Run them before you push:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`./scripts/check-local.sh` runs these plus the site, sample and publication checks. `./scripts/check-local.sh --all` also builds and tests WebAssembly and the Node.js and Python bindings. It needs `wasm32-unknown-unknown`, `npm ci` in `bindings/node`, and `bindings/python/.venv` with maturin and pytest.

For a quick look at a reader's output while you work:

```bash
cargo run --bin docsvg -- samples/source/sample.bpmn --output /tmp/out
cargo run --bin docsvg -- reverse /tmp/out/page-0001.svg --output /tmp/page.png
```

If you changed what a sample looks like, rebuild the samples and the site, then look at both:

```bash
cargo build --release
python3 scripts/make_samples.py
python3 scripts/build-site.py
python3 -m http.server 4173 --directory site
```

## Bindings {#bindings}

The bindings contain no parsing. A change to options or reports usually needs four edits: `ConvertOptions` in Rust, the option mapping in `bindings/python/src/lib.rs` and `bindings/node/src/lib.rs`, the Node.js type definitions in `bindings/node/index.d.ts` and the Python wrapper in `bindings/python/python/document_svg/__init__.py`, and the [developer reference](https://ryusui-hiro.github.io/document-svg/reference.html), which is generated from `content.json` by `scripts/build-site.py`.

Build and test them locally:

```bash
cd bindings/node && npm ci && npm run build && npm test
cd bindings/python && python3 -m venv .venv && VIRTUAL_ENV=$PWD/.venv .venv/bin/maturin develop && .venv/bin/python -m pytest tests
```

## Releases {#releases}

Releases are built by `.github/workflows/build-release.yml` for eight targets and published to GitHub Releases, npm, PyPI and crates.io by the `publish-*.yml` workflows. [docs/PUBLISHING.md](../../../docs/PUBLISHING.md) has the steps and what to check on each registry. Every release gets a `CHANGELOG.md` entry that says what changed for users, with numbers where a change was measured.

## Pitfalls {#pitfalls}

> [!WARNING]
> **`cargo package` leaves a stale build behind.** After it, delete `target/package` and run `cargo clean -p document-svg` before the next `cargo test`, or the tests run against a stale build.

> [!WARNING]
> **The Python tests need the module built first.** Run `maturin develop` before pytest. `No module named 'document_svg'` means the module was not built, not that the binding is broken.

> [!WARNING]
> **Never read an input without a limit.** Use `read_limited_file` or a bounded reader, never `std::fs::read`. See [Rules for readers](#reader-rules).

> [!WARNING]
> **Keep the output deterministic.** No hash-map iteration order, timestamps or random IDs in the SVG, or the pages stop diffing well.

> [!WARNING]
> **Never commit someone else's file as a sample.** Write a small synthetic file in `scripts/make_samples.py` instead.

## Related pages {#related}

- [Architecture](architecture.md): The pipeline and the way back, as diagrams.
- [Contributing a format](contributing-format.md): One real reader, step by step, with the limits it enforces.
- [How document-svg works](concepts.md): The ideas behind the pipeline.
- [Reference](https://ryusui-hiro.github.io/document-svg/reference.html): The public API the bindings expose.
- [Architecture notes](../../../docs/ARCHITECTURE.md): The design of the repository in more depth.
- [Publishing](../../../docs/PUBLISHING.md): How a release reaches every registry.
