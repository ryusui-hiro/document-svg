# Architecture

Two diagrams show where a file goes on its way to SVG and back, and which part of the repository handles each step.

## Before you begin {#before}

- [Inside document-svg](internals.md) for the repository map and the checks; this page is the picture that goes with it.
- A clone of the repository and Rust, to run the commands below with `cargo run --bin docsvg --`.
- A release build (`cargo build --release`) only if you redraw the diagrams.

## One file, end to end {#trace}

These four commands take the sample `.properties` file through every box on this page. Run them from the repository root:

```bash
cargo run --bin docsvg -- samples/source/sample.properties --output out/properties
cargo run --bin docsvg -- transform out/properties/page-0001.svg --output out/small.svg --minify --precision 2
cargo run --bin docsvg -- reverse out/properties --output out/properties.pptx
cargo run --bin docsvg -- samples/source/sample.drawio --output out/drawio --embed-drawio-source
```

The first writes `page-0001.svg` and `conversion.json`, with one warning about a duplicate key. The second makes the page a little smaller. The third packs it into a slide as a picture. The fourth keeps the diagram's own source inside each page, so `reverse out/drawio --output out/sample.drawio` gives back editable shapes.

> [!NOTE]
> docsvg never writes into a folder that already has files in it. To run these commands again, delete `out/` first.

## From a file to SVG pages {#forward}

![The forward pipeline: an input file is detected, read by one reader into page IR under explicit limits, then written as SVG files or handed to the caller in memory](../../../site/assets/diagrams/pipeline.en.svg)

| Step | Where | What it guarantees |
|---|---|---|
| Detect | `SourceFormat::detect` in `src/convert.rs` | The file name decides first. Shared extensions (`.xml`, `.dat`, `.sch`) are told apart by their first bytes. |
| Reader | `src/<family>/<format>.rs` | One reader per format. It reads through a limit, never runs or fetches anything, and turns what it cannot draw into a warning. |
| Page IR | `src/ir.rs` | `Page` and `Node` values in points. Every reader produces the same model, so the writer knows nothing about formats. |
| Sink | `PageConsumer` in `src/convert.rs` | `PageSink` writes each page as it arrives; `BytePageSink` hands it to your callback. A page is dropped once written. |
| Writer | `svg::write_page` in `src/svg.rs` | The only place SVG text is made. The same page and options give the same bytes. |

> [!IMPORTANT]
> The reader hands over **one page at a time**. Memory follows the largest page, not the whole document, which is why `conversion.json` reports `largest_page_ir_bytes`.

## Step by step through the code {#steps}

This is what `convert_path` in `src/convert.rs` does with one file, in order. The command line and the Python and Node.js `convert` functions all end up here.

1. **Check the output folder.** It must not exist yet or be empty; otherwise the call fails with `invalid input: output directory must be empty` before anything is read.
2. **Open a staging folder.** Pages are written to a hidden `.docsvg-…` folder next to the output, so a failed conversion leaves no half-written pages behind.
3. **Check the input.** It must be a regular file no larger than `max_input_bytes`, and `jobs` must be at least 1.
4. **Detect the format** with `SourceFormat::detect`: the file name first, then the first bytes for shared extensions.
5. **Run the reader.** The `match format` in `convert_path_into` calls one reader's `convert(input, options, &mut sink)`, which hands over pages one at a time and returns the document's warnings.
6. **Write each page** as it arrives. `PageSink::consume` checks `max_pages`, writes `page-NNNN.svg` (or `.svgz`) with `write_page`, records the page in the report and drops it.
7. **Write the report.** `conversion.json` gets the format, the timing, every page and the warnings.
8. **Publish.** The staging folder becomes the output folder in one rename. In an existing empty folder the pages are moved in first and `conversion.json` last, so its presence means the conversion finished.

> [!TIP]
> Wait for `conversion.json`, not for the first page, if another process watches the output folder: it is written last.

## Tidying SVG and going back {#after}

![After conversion: transform makes an SVG smaller or recolours it; reverse reads SVG pages and writes Office and PDF files with each page as a picture, draw.io with editable shapes when the source is embedded, or CAD, 3D, image and code files](../../../site/assets/diagrams/after.en.svg)

- **`transform`** (`transform_svg`, `src/transform/`) reads SVG and writes SVG or SVGZ. It never sees the original file.
- **`reverse`** (`svg_to_document`, `src/reverse.rs`) reads SVG pages and packs them into another format. Office files and PDF get each page as a vector picture, so the slide or document does not get its original text boxes and tables back.
- **draw.io** is the one round trip. With `--embed-drawio-source` each page carries the diagram it came from, and `reverse` restores it as shapes. Without it, a page becomes a picture inside a diagram.
- **CAD, 3D, images and code** get the page's geometry, its pixels or a component that draws it, depending on the target.

> [!NOTE]
> `reverse` says which of these happened in its warnings, for example "original document semantics are not reconstructed". Pass that on rather than implying an editable document.

## How these diagrams are drawn {#diagrams}

The diagrams are draw.io files converted by docsvg itself. `scripts/make-diagrams.py` holds the layout and the labels in English, Japanese and Chinese, writes `docs/diagrams/*.drawio`, and converts each one into `site/assets/diagrams/`:

```bash
cargo build --release
python3 scripts/make-diagrams.py
python3 scripts/make-diagrams.py --check
```

`site/assets/diagrams/manifest.json` records the docsvg version and the SHA-256 of every source and SVG. `--check` needs no docsvg and fails when a source no longer matches the script or an SVG no longer matches its source; `tests/test_site.py` runs it. The site build only links the SVGs, so it stays the same on every machine.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Do not edit a diagram SVG by hand.** Change the layout in `scripts/make-diagrams.py` and run it again; `--check` fails on an SVG that does not match its source.

> [!WARNING]
> **A reader builds pages, not SVG.** Writing SVG text inside a reader skips the writer's escaping, its number formatting and its deterministic output.

> [!WARNING]
> **A round trip needs the source in the SVG.** Without `--embed-drawio-source` on the way out, `reverse` can only place each page as a picture.

## Related pages {#related}

- [Inside document-svg](internals.md): The repository map, the page model and the checks CI runs.
- [Module map](modules.md): Every entry of `src/` behind these boxes.
- [Contributing a format](contributing-format.md): A walkthrough of one real reader, with the limits every reader enforces.
- [How document-svg works](concepts.md): The same pipeline from a user's point of view.
- [Reading the report](reports.md): What `conversion.json` contains, field by field.
