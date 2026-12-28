# Contributing a format

This walkthrough follows a real reader, the one for Java `.properties` files, from the first byte it reads to the test that keeps it working; copy its shape for a new format.

## Before you begin {#before}

- [Inside document-svg](internals.md) and [Architecture](architecture.md) read first, for the repository map and where a reader sits.
- A small file in the new format that you wrote yourself. It becomes the sample and the test fixture, so it must not be someone else's file.
- `cargo test --workspace --locked` passing on your clone before you start.

## The entry point {#entry}

Every reader has one function with this signature. Here is the whole of it for `.properties`:

```rust src/document/properties.rs
pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(
        path,
        options.max_input_bytes.min(MAX_PROPERTIES_BYTES),
        "Java properties input",
    )?;
    let (rows, warnings) = parse_properties(&bytes)?;
    if options.max_pages == 0 {
        return Err(Error::LimitExceeded(
            "Java properties conversion requires at least one page; max_pages is zero".into(),
        ));
    }
    let blocks = rows_to_blocks(&rows)?;
    let mut page_sink = PropertiesPageSink {
        inner: sink,
        warnings: &warnings,
    };
    render_blocks_to_pages(&blocks, &mut page_sink, options)?;
    Ok(warnings)
}
```

Read it top to bottom; most readers have the same four steps:

1. **Read through a limit.** The smaller of the caller's `max_input_bytes` and the format's own cap.
2. **Parse into plain data.** `parse_properties` returns rows and warnings and never touches SVG.
3. **Check the page budget** before drawing anything.
4. **Hand pages to the sink.** This reader reuses the shared table renderer, `render_blocks_to_pages`. A drawing format builds `Page` values itself and calls `sink.consume(page)` for each.

## Five places to touch {#checklist}

1. **The reader**, `src/<family>/<name>.rs`, with the `convert` function above. Declare it in the family's `mod.rs`, as `src/document/mod.rs` does with `pub mod properties;`.
2. **Detection and dispatch.** Add a `SourceFormat` variant, then a `FormatSpec` entry in the family's table in `src/convert.rs`. The entry names the format, the extensions that select it and the converter to call, so `SourceFormat::detect` and the dispatch both find it there:

   ```rust src/convert.rs
   const SETTINGS_AND_TABLE_FORMATS: &[FormatSpec] = &[
   // …
   FormatSpec {
       format: SourceFormat::Properties,
       name: "JAVA PROPERTIES",
   // …
       extensions: &["properties"],
       convert: crate::document::properties::convert,
   },
   ```

3. **The format list.** An entry in `site/assets/data/formats.json` with the extension, the tier (`A`, `B`, `C` or `D`), `reverse` and a note in English, Japanese and Chinese that states the limits. `docsvg formats` and [the formats page](https://ryusui-hiro.github.io/document-svg/formats.html) are built from it.
4. **A sample.** A `build_<name>` function in `scripts/make_samples.py` that writes a small synthetic file, registered in its table:

   ```python scripts/make_samples.py
   "sample.properties": build_properties,
   ```

5. **Tests** in `tests/`, described in [Test it](#test).

## Limits every reader enforces {#limits}

Every limit ends in `Error::LimitExceeded`, never a panic, an endless loop or a huge allocation. These are the ones a reader must not skip.

### Input size {#input-size}

`read_limited_file` reads at most one byte more than the limit, so even a huge file costs no more than the limit:

```rust src/convert.rs
pub(crate) fn read_limited_file(path: &Path, max_bytes: u64, context: &str) -> Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::LimitExceeded(format!(
            "{context} exceeds maximum bytes ({max_bytes})"
        )));
    }
    Ok(bytes)
}
```

> [!IMPORTANT]
> Never call `std::fs::read` on an input. Use `read_limited_file`, or a bounded reader such as `ZipPackage`, with the smaller of the caller's option and your format's cap.

### Counts inside the file {#counts}

A small file can still describe a million rows. Give each count a named cap at the top of the reader:

```rust src/document/properties.rs
const MAX_PROPERTIES_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PROPERTIES_LINES: usize = 100_000;
const MAX_PROPERTIES_LINE_BYTES: usize = 1024 * 1024;
const MAX_PROPERTIES_LOGICAL_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROPERTIES_ROWS: usize = 200_000;
const MAX_PROPERTIES_SCALAR_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROPERTIES_PATH_BYTES: usize = 4 * 1024;
const MAX_PROPERTIES_RENDERED_BYTES: usize = 32 * 1024 * 1024;
```

and check it in the loop, before the work it limits:

```rust src/document/properties.rs
physical_lines = physical_lines.saturating_add(1);
if physical_lines > MAX_PROPERTIES_LINES {
    return Err(Error::LimitExceeded(format!(
        "Java properties input exceeds {MAX_PROPERTIES_LINES} physical lines"
    )));
}
```

### XML {#xml}

XML formats parse through `parse_xml_tree` with explicit limits on events, nodes, depth and text:

```rust src/document/opml.rs
let root = parse_xml_tree(
    &bytes,
    &XmlLimits {
        max_events: options.max_xml_events.min(MAX_OPML_XML_EVENTS),
        max_nodes: MAX_OPML_XML_NODES,
        max_depth: MAX_OPML_XML_DEPTH,
        max_text_bytes: MAX_OPML_TEXT_BYTES,
    },
    "OPML",
)?;
```

It refuses a document type declaration outright, so no entity is ever expanded or fetched:

```rust src/geospatial/xml_tree.rs
Event::DocType(_) => {
    return Err(Error::InvalidInput(format!(
        "{context} document type declarations are not supported"
    )));
}
```

> [!IMPORTANT]
> `max_depth` is what stops a deeply nested file from overflowing the stack. A reader that walks its own tree recursively needs its own depth cap too.

### ZIP packages {#zip}

Open a package with the caller's per-entry limit and read parts one at a time; never extract to disk:

```rust src/document/epub.rs
let mut archive = ZipPackage::open(path, options.max_zip_entry_bytes)
    .map_err(|error| Error::InvalidInput(format!("failed to open EPUB archive: {error}")))?;
```

### Summary {#limit-table}

| Limit | Where it comes from | When it is hit |
|---|---|---|
| Input bytes | `options.max_input_bytes`, capped by the format | `Error::LimitExceeded` before parsing |
| Bytes per ZIP entry | `options.max_zip_entry_bytes` | `Error::LimitExceeded` for that part |
| XML events | `options.max_xml_events`, capped by the format | `Error::LimitExceeded` while parsing |
| Pages | `options.max_pages` | `Error::LimitExceeded` when the document needs more pages |
| Rows, lines, depth, text | `MAX_*` constants in the reader | `Error::LimitExceeded` naming the cap |

## Errors and warnings {#errors}

Pick the error by what went wrong, because the message prefix tells the caller what to do:

| Variant | Message starts with | Use it when |
|---|---|---|
| `Error::InvalidInput` | `invalid input:` | The file is not this format, or is broken. |
| `Error::Unsupported` | `unsupported input:` | The file is valid but uses a version or feature the reader does not handle. |
| `Error::LimitExceeded` | `safety limit exceeded:` | A limit above was hit. |

```rust src/document/opml.rs
if root.name != "opml" {
    return Err(Error::InvalidInput("OPML XML root must be opml".into()));
}
let version = root.attribute("version").unwrap_or_default();
if version != "1.0" && version != "2.0" {
    return Err(Error::Unsupported(format!(
        "OPML version '{version}' is unsupported; expected 1.0 or 2.0"
    )));
}
```

Anything the reader reads but does not draw is a warning, not an error. The `.properties` reader wraps the sink so that every page carries the document's warnings and its format name:

```rust src/document/properties.rs
impl PageConsumer for PropertiesPageSink<'_> {
    fn consume(&mut self, mut page: crate::ir::Page) -> Result<()> {
        page.source_format = "properties".into();
        if page.title.is_empty() {
            page.title = "Java properties".into();
        }
        for warning in self.warnings {
            page.warn(warning.clone());
        }
        self.inner.consume(page)
    }
}
```

`page.warn` drops repeats, so a warning raised once per row still appears once in `conversion.json`.

## Deterministic output {#determinism}

The same input must give the same bytes. A `HashMap` is fine for looking things up, but the order of the output must come from the file. The reader keeps a `HashMap` of positions and a `Vec` of rows:

```rust src/document/properties.rs
if rows.len() >= MAX_PROPERTIES_ROWS {
    return Err(Error::LimitExceeded(format!(
        "Java properties input exceeds {MAX_PROPERTIES_ROWS} distinct keys"
    )));
}
key_positions.insert(key.clone(), rows.len());
rows.push(PropertyRow { key, value });
```

> [!TIP]
> Convert your sample twice into two folders and run `diff -r` on them. Any difference is a bug.

## Test it {#test}

Add at least two tests: one that converts the sample and checks what came out, and one that feeds a broken or oversized input and expects the right error. The `.properties` test checks the report, the text and that the page really has ink:

```rust tests/visual_verification.rs
let report = convert_path(&input, &output, &ConvertOptions::default())?;
assert_eq!(report.source_format, SourceFormat::Properties);
assert_eq!(report.page_count, 1);
assert!(
    report
        .warnings
        .iter()
        .any(|warning| warning.contains("duplicate"))
);
let svg = fs::read(output.join("page-0001.svg"))?;
let text = std::str::from_utf8(&svg)?;
assert!(text.contains("Café"));
```

Run the one test while you work, then everything CI runs:

```bash
cargo test --locked --test visual_verification java_properties
./scripts/check-local.sh
```

## A format outside the repository {#external}

A reader that cannot live in this repository — a company's own format, or one whose licence does not fit — can be registered from another crate instead. This is the cargo feature `format-plugins`. It is **unstable**: it is not in the default features, and it is outside the crate's semver promise until it is stabilised, so a minor release may change it.

```toml
[dependencies]
document-svg = { version = "2", features = ["format-plugins"] }
```

```rust
use document_svg::ir::Page;
use document_svg::plugin::{BoundedInput, Converter, ExternalFormat, PageOutput};
use document_svg::{ConvertOptions, Result};

fn read_plan(
    input: &mut BoundedInput<'_>,
    _options: &ConvertOptions,
    pages: &mut dyn PageOutput,
) -> Result<Vec<String>> {
    let bytes = input.read_all()?; // Error::LimitExceeded past max_input_bytes
    let mut page = Page::new(1, 320.0, 180.0, "ACME PLAN");
    page.title = format!("{} bytes", bytes.len());
    pages.push_page(page)?; // Error::LimitExceeded past max_pages
    Ok(Vec::new()) // warnings about the document as a whole
}

fn main() -> Result<()> {
    let converter = Converter::builder()
        .format(ExternalFormat::new("acme-plan", "ACME PLAN", ["aplan"], read_plan)?)?
        .build();
    let report = converter.convert_path("site.aplan", "out", &ConvertOptions::default())?;
    println!("{}", report.source_format); // acme-plan
    Ok(())
}
```

`Converter::convert_path` is `convert_path` with the formats you registered: it writes the same pages and the same `conversion.json`, whose `source_format` is the id of your format. A converter with no registered format behaves exactly as `convert_path` does. `examples/external_format.rs` is a complete reader to copy.

What is different from a reader inside the repository:

- **You get bytes, not a path.** `BoundedInput::read_all` and `BoundedInput::reader` refuse a file larger than `max_input_bytes` with `Error::LimitExceeded`.
- **Pages go through `PageOutput`.** It numbers them in the order they arrive and refuses the page after `max_pages` with `Error::LimitExceeded`.
- **Everything else in [Limits every reader enforces](#limits) is yours to enforce.** The crate cannot bound the loops and allocations inside your reader.
- **A panic in your reader becomes an error**, not a crash of the caller (except in a build with `panic = "abort"`).

Detection cannot be taken over. The built-in checks on the file name, its endings and its extension run first; a registered extension is looked up only when none of them decided; the built-in content sniffing runs after that. Registering an extension that a built-in format uses — in a descriptor, a file-name ending, a content rule or a hand-written check such as `.xml` or `.json` — is an error, and so is the same extension in two external formats. For a file without an extension, or with one a built-in format owns, name your format: `converter.convert_as("acme-plan", input, output, &options)`.

To let `docsvg` users add a format without writing Rust, package it as a folder with a manifest and a command: see [Format plugins](format-plugins.md).

An external format is selected by extension only, is not listed in `formats.json`, and is not available in the browser build or through `convert_bytes`.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Unbounded reads.** `std::fs::read`, `read_to_end` without `take`, or a `Vec` that grows with the file's own counts all let a small file use unbounded memory. See [Limits every reader enforces](#limits).

> [!WARNING]
> **Counting after the work.** Check a cap before you push the row or descend into the child. Use `saturating_add` for counters so an overflow cannot wrap past the check.

> [!WARNING]
> **Following what the file points to.** Never resolve external entities, open linked files or fetch URLs. Show a link as text and say in a warning what was not loaded.

> [!WARNING]
> **Output order from a hash map.** Iterating a `HashMap` or `HashSet` changes the SVG from run to run. Keep a `Vec` in file order, as in [Deterministic output](#determinism).

> [!WARNING]
> **A format that is not in `formats.json`.** `docsvg formats` compiles it in, and the site and `tests/test_site.py` read it; a reader missing from it is a reader nobody can find.

## Related pages {#related}

- [Inside document-svg](internals.md): The page model, the rules for readers and the checks CI runs.
- [Architecture](architecture.md): Where a reader sits between detection and the SVG writer.
- [Module map](modules.md): Which folder a new reader belongs in.
- [Supported formats](https://ryusui-hiro.github.io/document-svg/formats.html): Every format with its tier, its limits and whether it can be reversed.
- [Architecture notes](../../../docs/ARCHITECTURE.md): Each reader's limits and what it leaves out, format by format.
