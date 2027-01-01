# Rust

The `document-svg` crate is the converter itself, for conversion inside a Rust program without spawning a process.

The command, the Python package and the npm package are thin layers over it. The full API documentation is on [docs.rs](https://docs.rs/document-svg).

## Before you begin {#before}

- Rust 1.89 or newer (stable).
- The crate in your `Cargo.toml`:

```bash
cargo add document-svg
```

> [!IMPORTANT]
> The public API is the crate root (the functions below, their option and report types, and `Error`) plus the `ir`, `svg`, `svgz` and `vectorize` modules. Other modules hold the format readers and can change between releases.

## Convert a file to a folder {#convert-path}

```rust
use document_svg::{convert_path, ConvertOptions};

fn main() -> document_svg::Result<()> {
    let options = ConvertOptions {
        jobs: 4,
        max_pages: 200,
        ..ConvertOptions::default()
    };
    let report = convert_path("report.pdf", "out/report", &options)?;

    println!("{}: {} pages", report.source_format, report.page_count);
    for page in &report.pages {
        if !page.warnings.is_empty() {
            println!("page {}: {:?}", page.number, page.warnings);
        }
    }
    Ok(())
}
```

`convert_path` writes `page-NNNN.svg` and `conversion.json` into a new or empty folder and returns the same report as a `ConversionReport`, which implements `serde::Serialize`.

## Convert from memory {#convert-bytes}

`convert_bytes` reads a document you already have in memory and hands you each page as soon as it is drawn. Nothing touches the disk, which suits servers and WebAssembly:

```rust
use document_svg::{convert_bytes, ByteConvertLimits, ConvertOptions};

fn pages_of(name: &str, bytes: &[u8]) -> document_svg::Result<Vec<String>> {
    let options = ConvertOptions {
        max_input_bytes: 20 * 1024 * 1024,
        max_pages: 50,
        ..ConvertOptions::default()
    };
    let mut pages = Vec::new();
    let report = convert_bytes(name, bytes, &options, ByteConvertLimits::default(), |page| {
        pages.push(page.svg);
        Ok(())
    })?;
    eprintln!("{} pages, {} warnings", report.page_count, report.warnings.len());
    Ok(pages)
}
```

- `name` is only used to choose the format from its extension, as with a path.
- The callback receives an `SvgPage` with `number`, `svg`, `width_points`, `height_points` and `warnings`. Return an error from it to stop the conversion early.
- `ByteConvertLimits` bounds the SVG kept in memory: `max_page_svg_bytes` (64 MiB), `max_total_svg_bytes` (256 MiB) and the text extracted for search.

## ConvertOptions {#options}

| Field | Default | What it does |
|---|---|---|
| `jobs` | `1` | PDF pages converted at once. |
| `max_input_bytes` | 512 MiB | Largest input. |
| `max_zip_entry_bytes` | 128 MiB | Largest expanded part inside a PDF or ZIP-based file. |
| `max_pages` | `10_000` | Most pages, slides or sheets. |
| `max_xml_events` | `5_000_000` | Most XML parser steps per part. |
| `include_metadata` | `true` | Provenance metadata in each SVG. |
| `precision` | `5` | Decimal places in coordinates. |
| `outline_embedded_pdf_text` | `false` | Draw the fonts embedded in PDF and Word files as outlines. |
| `embed_drawio_source` | `false` | Keep the draw.io source in each SVG. |
| `raster_tones` | `8` | Gray levels for traced images. |
| `raster_fidelity` | `RasterFidelity::Standard` | `RasterFidelity::High` traces more closely. |
| `svgz` | `false` | `convert_path` only: gzip-compressed pages. |
| `stencil_paths` | empty | draw.io shape libraries. |

> [!TIP]
> Always start from `ConvertOptions::default()` with `..`, so new fields in later releases keep their defaults.

## Write SVG back into another format {#reverse}

```rust
use document_svg::{svg_to_document, ReverseOptions};

let report = svg_to_document("out/report", "report-review.pptx", &ReverseOptions::default())?;
println!("{} pages as {}", report.page_count, report.output_format);
```

The output extension chooses the format, as with `docsvg reverse`. Set `editable` to rebuild PPTX, DOCX, XLSX or draw.io output as editable objects ([what that covers](cli.md#reverse-editable)):

```rust
use document_svg::{svg_to_document, ReverseOptions};

let options = ReverseOptions { editable: true, ..ReverseOptions::default() };
let report = svg_to_document("out/report", "report-editable.docx", &options)?;
if let Some(summary) = &report.editable {
    println!("{} paragraphs, {} kept as pictures", summary.paragraphs, summary.element_pictures);
}
```

As with `ConvertOptions`, build `ReverseOptions` with `..ReverseOptions::default()` so later fields keep their defaults.

## Tidy an SVG {#transform}

```rust
use document_svg::{transform_svg, TransformOptions};

let svg = std::fs::read("out/report/page-0001.svg")?;
let options = TransformOptions { minify: true, precision: Some(2), ..TransformOptions::default() };
let small: Vec<u8> = transform_svg(&svg, &options)?;
```

## SVGZ {#svgz}

```rust
use document_svg::svgz;

let packed = svgz::compress(&svg)?;                         // gzip, deterministic output
let unpacked = svgz::decompress(&packed, 64 * 1024 * 1024)?; // bounded expansion
assert_eq!(unpacked, svg);
```

## Trace grayscale pixels you already have {#vectorize}

If your program already holds an image (from a camera, a renderer or a model), trace it without writing a PNG first:

```rust
use document_svg::svg::{write_page, SvgOptions};
use document_svg::vectorize::{vectorize_tones_with_options, ToneTraceOptions};

fn trace(width: usize, height: usize, gray: &[u8]) -> document_svg::Result<String> {
    let mut options = ToneTraceOptions::new(4);   // four gray levels
    options.measure_accuracy = true;
    let trace = vectorize_tones_with_options(width, height, gray, &options)?;
    if let Some(accuracy) = &trace.accuracy {
        eprintln!("pixels in the wrong band: {:.2}%", accuracy.mismatch * 100.0);
    }
    let mut svg = Vec::new();
    write_page(&trace.page, &mut svg, SvgOptions::default())?;
    Ok(String::from_utf8(svg).expect("SVG is UTF-8"))
}
```

`gray` holds one byte per pixel, row by row (0 is black). [Images to SVG](images.md#tiles) explains thresholds and tiles.

## Errors {#errors}

Every function returns `document_svg::Result<T>`. The `Error` variants tell you what to do next:

| Variant | Meaning |
|---|---|
| `InvalidInput` | The input or an argument is invalid, for example the output folder is not empty. |
| `Unsupported` | The format is not recognised, or a feature is not supported. |
| `LimitExceeded` | A safety limit was reached. |
| `Io`, `Pdf`, `Xml`, `Zip`, `Json` | Reading or parsing failed in that layer. |

```rust
match convert_path(input, output, &options) {
    Ok(report) => println!("{} pages", report.page_count),
    Err(document_svg::Error::LimitExceeded(why)) => eprintln!("too large: {why}"),
    Err(document_svg::Error::Unsupported(why)) => eprintln!("not supported: {why}"),
    Err(error) => return Err(error.into()),
}
```

## Building for WebAssembly {#wasm}

`convert_bytes` compiles for `wasm32-unknown-unknown`; the repository's browser viewer in `bindings/wasm` is built that way. PDF page parallelism (`jobs`) has no effect there.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Use only the public API.** Modules other than the crate root, `ir`, `svg`, `svgz` and `vectorize` can change in any release.

> [!WARNING]
> **`cargo add` does not install the command.** The `docsvg` program is built by `cargo install document-svg --locked`; adding the crate only adds the library.

> [!WARNING]
> **The output folder must be new or empty.** `convert_path` returns `Error::InvalidInput` before it writes anything into a folder that has files in it.

> [!WARNING]
> **`jobs` does nothing in WebAssembly.** PDF page parallelism has no effect on `wasm32-unknown-unknown`. See [Building for WebAssembly](#wasm).

## Related pages {#related}

- [docs.rs](https://docs.rs/document-svg): The full API documentation.
- [Reference: Rust](https://ryusui-hiro.github.io/document-svg/reference.html#rust): Functions, options and errors on one page.
- [Images to SVG](images.md): Thresholds, tiles and the accuracy measure of the tracer.
- [Inside document-svg](internals.md): The page model and how a reader is written.
