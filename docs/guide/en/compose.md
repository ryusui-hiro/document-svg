# Diagrams from a visual spec

`docsvg compose` draws a one-page explanatory diagram, written as JSON, into SVG, PNG, PDF and PowerPoint at once, and reports what each file keeps editable.

A visual spec is meant for diagrams an app or a language model writes: an architecture overview, a process, an infographic. It keeps what the diagram says apart from where things go, so a label, the theme or a new box is changed once in the spec and every file is drawn again. The relations between elements and the data the diagram was made from are written beside the drawing as a sidecar, so nothing has to be read back out of path data.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- A spec file. `docsvg compose --schema` prints the JSON Schema, which is also [`schemas/visual-spec-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/visual-spec-1.0.schema.json) in the repository.
- Pictures the spec shows, as files beside it or as `data:` URIs. Nothing is fetched from the network.

## Draw a spec {#compose}

<!-- tabs -->
### Command line

```bash
docsvg compose diagram.json --output out
docsvg compose diagram.json --output out --format svg,pptx --name overview
```

### Rust

```rust
use document_svg::visual_spec::{compose_files, ComposeOptions, ExportOptions};

let report = compose_files(
    "diagram.json".as_ref(),
    "out".as_ref(),
    &[],
    &ComposeOptions::default(),
    &ExportOptions::default(),
)?;
for output in &report.outputs {
    println!("{:?}: {} text boxes editable", output.format, output.editable.text);
}
```
<!-- /tabs -->

The output folder receives:

| File | What it is |
|---|---|
| `diagram.svg` | The drawing. Each element is a `<g>` whose `id` is the element's id |
| `diagram.png`, `diagram.pdf`, `diagram.pptx` | The other formats, drawn from that SVG |
| `diagram.sidecar.json` | Every element's id, frame, text and data, the relations, each connector's ends and route, the assets and the input data |
| `diagram.spec.json` | The spec as drawn, after any `--change` |
| `diagram.report.json` | What each format kept, what went wrong with text and pictures, and how long each step took |

Files of the same names are replaced, so running the command again regenerates everything.

## What a spec holds {#spec}

```json
{
  "version": "1.0",
  "units": "px",
  "canvas": {"width": 640, "height": 240},
  "theme": {"preset": "light"},
  "assets": {"logo": {"src": "assets/logo.png"}},
  "elements": [
    {"id": "web", "type": "shape", "text": "Web アプリ"},
    {"id": "db", "type": "shape", "shape": "rounded_rect", "text": "Database", "data": {"engine": "postgresql"}},
    {"id": "logo", "type": "image", "asset": "logo", "alt": "Company logo"},
    {"id": "c1", "type": "connector", "relation": "r1", "text": "SQL"}
  ],
  "relations": [{"id": "r1", "from": "web", "to": "db", "kind": "reads-writes"}],
  "placement": {
    "web": {"x": 40, "y": 80, "width": 160, "height": 70},
    "db": {"x": 420, "y": 80, "width": 160, "height": 70},
    "logo": {"x": 580, "y": 16, "width": 40, "height": 40}
  },
  "data": {"source": "inventory.csv"}
}
```

| Section | Holds |
|---|---|
| `canvas` | The page size, which is the output size of every format, and its background |
| `units` | `px` (default), `pt`, `mm` or `in`, for every length |
| `theme` | A preset (`light`, `dark`, `print`), the font, sizes and colours by name |
| `elements` | The content in paint order: `text`, `shape` (`rect`, `rounded_rect`, `ellipse`, `diamond`, `path`), `image`, `group` with `children`, and `connector` |
| `relations` | What a link means, by the ids it joins; a connector draws one |
| `assets` | Pictures by id: a path relative to the spec, or a `data:` URI |
| `placement` | Where each element sits, by id |
| `data`, `extensions` | Your input data and settings for other tools, kept unchanged |

Ids are letters of any script, digits, `_` and `-`, and are shared by elements and relations. Colours are `#RRGGBB`, `#RGB`, `none`, or a theme colour name: `background`, `surface`, `group`, `primary`, `on_primary`, `accent`, `text`, `muted`, `border`, `connector`.

## Placement and layout {#placement}

`x` and `y` are relative to the canvas, or to the group an element is in. Size comes from `width` and `height`, or from the content: a shape grows to its label, a picture takes its own proportions, a group wraps its children.

A group whose placement has a `layout` places the children that have no `x` and `y` itself:

```json
"placement": {
  "private": {"x": 300, "y": 60, "layout": {"direction": "column", "gap": 24, "padding": 16}}
}
```

`direction` is `row`, `column` or `grid` (with `columns`). Connectors need no placement: they run between the sides of the elements they join that face each other, or the `side` given, `straight` or `elbow` (horizontal and vertical segments only), with arrowheads at `end` (default), `start`, `both` or `none`.

Text wraps at spaces, between characters in Japanese and Chinese, and inside a word only when the word alone is too wide. Text that still does not fit is made up to 40 % smaller (`overflow: shrink`, the default), cut at its frame (`clip`) or left to run over (`visible`), and each case is reported.

## Check a spec {#validate}

```bash
docsvg compose diagram.json --check
```

Every finding has a code, a JSON Pointer to where it is, the element, the reason and what to do. Errors stop the drawing; warnings do not.

| Code | Means |
|---|---|
| `schema` | The JSON does not parse or does not follow the schema; the path is the line and column |
| `undefined-id`, `undefined-asset` | A connector, relation, placement or image names something that does not exist |
| `unresolved-asset` | A picture cannot be read: missing, outside the spec's folder, a URL, or not PNG, JPEG, GIF, WebP or SVG |
| `invalid-coordinate`, `missing-placement` | A size of 0 or less, only one of `x` and `y`, a number too large, or no position at all |
| `duplicate-id`, `invalid-id`, `invalid-color`, `invalid-style` | What the names say |
| `text-shrunk`, `text-overflow`, `text-clipped`, `outside-canvas` | Layout warnings, estimated without fonts |

`--allow-missing-assets` turns `unresolved-asset` into a warning and draws a marked placeholder instead of the picture.

## Change it once, regenerate everything {#changes}

A change file is a JSON array of edits applied to the spec in order, all or none:

```json
[
  {"op": "set_text", "id": "web", "text": "Order API"},
  {"op": "set_theme", "theme": {"preset": "dark"}},
  {"op": "add_element", "parent": "private", "element": {"id": "cache", "type": "shape", "text": "Cache"}},
  {"op": "add_element", "element": {"id": "c2", "type": "connector", "from": "web", "to": "cache"}}
]
```

```bash
docsvg compose diagram.json --output out --change edits.json
```

The other edits are `set_style`, `remove_element`, `set_placement`, `set_data`, `set_relation` and `set_asset`. `out/diagram.spec.json` is the changed spec, ready to be the next input.

## What each format keeps {#formats}

| Format | Kind | What stays editable | What becomes a picture |
|---|---|---|---|
| SVG | Vector | Text as `<text>`, shapes and connectors as paths, each element a group with its id | The asset pictures, embedded as they are |
| PNG | Raster, 96 dpi | Nothing | The whole page |
| PDF | Raster, 96 dpi | Nothing; the text is not selectable | The whole page: the current PDF exporter embeds the drawn page as an image |
| PPTX | Vector | Shapes, text boxes, pictures, groups and straight connector lines, named by the spec's ids | Anything the editable rebuild cannot represent, counted by reason |

In PowerPoint, connectors are not glued to the shapes they join, arrowheads are separate triangles, a label is a text box grouped with its shape rather than the shape's own text, and rounded rectangles, ellipses and diamonds are freeform shapes. Relations and data are in the sidecar only. No format is the source of another application: there are no spreadsheet formulas or CAD constraints to recover.

## The report and the sidecar {#report}

`diagram.report.json` has, for each format, `fidelity`, `editable` counts (`text`, `shapes`, `connectors`, `images`, `groups`, `pictures`), `kept_as_pictures`, `connectors`, `unsupported` and the exporter's `warnings`, with the file size and the time it took. Above them:

- `text.missing_glyphs`: characters no installed font draws, by element, with their code points.
- `text.overflow`: lines that run out of their frame (`overflow`) or are cut there (`clipped`) when drawn with the installed fonts, with both boxes in points.
- `unresolved_assets` and `placeholders`: pictures that could not be loaded and the images drawn in their place.
- `timings` (checking, layout, SVG) and `export_ms`, kept apart from each output's own time.

The sidecar lists every element depth first with `parent`, `frame` in the spec's units, `text` and the `lines` it was broken into, `data`, and for connectors `from`, `to`, `relation` and `points`. The same spec with the same settings gives the same SVG, sidecar, PNG, PDF and PPTX, byte for byte, on one machine.

## In the browser {#browser}

The WebAssembly package checks, lays out and draws a spec to SVG and the sidecar, with no files and no network:

```javascript
import initializeWasm, { compose_visual_spec } from './pkg/document_svg_wasm.js'
await initializeWasm()
const result = compose_visual_spec(JSON.stringify(spec), { changes: JSON.stringify(edits) })
if (result.ok) preview.src = URL.createObjectURL(new Blob([result.svg], { type: 'image/svg+xml' }))
else console.table(result.diagnostics)
```

Pictures must be `data:` URIs there. `result.capabilities` lists PNG, PDF and PPTX with `available: false` and `runs: "native"`: they are written by the native exporter, which reads and writes files and draws text with the system's fonts.

## Models and agents {#models}

docsvg never calls a model. An app puts its model behind the `SpecProvider` trait and calls `generate`, which validates each answer and sends the findings back for another attempt; `FakeProvider` answers from a list, so tests and CI run offline with no keys and no downloads.

```rust
use document_svg::visual_spec::{generate, FakeProvider, GenerateOptions, InlineAssetsOnly};

let mut provider = FakeProvider::new([answer_json]);
let generated = generate(&mut provider, "Draw the order system", &InlineAssetsOnly, &GenerateOptions::default())?;
```

Over MCP, `compose_visual` takes `spec` or `path`, `output`, `formats`, `changes`, `allow_missing_assets` and `check_only`, and returns the findings or the report. It writes only inside the folders the server may use.

For slides whose numbers must come from data, such as an approval deck, `docsvg compose deck` runs the same loop page by page with more checks (numbers typed into text, overlaps, margins, alignment, text drawn with the installed fonts) and sends the page back drawn as a PNG. See [Approval decks](approval-decks.md).

## Pitfalls {#pitfalls}

> [!WARNING]
> The layout measures text with fixed character widths, not fonts, so it is the same everywhere. Real fonts can be wider: read `text.overflow` in the report, or look at the PNG, before you trust a tight box.

> [!WARNING]
> The PDF is a picture of the page at 96 dpi. For print, or text a reader can select, use the SVG or the PPTX.

> [!WARNING]
> PowerPoint connectors are not glued to shapes. Moving a box in PowerPoint leaves its connectors where they were; change the spec and compose again instead.

> [!WARNING]
> A missing picture refuses the spec unless `--allow-missing-assets` is given, and then a red placeholder is drawn. Do not ship the result without reading `unresolved_assets`.

## Related pages {#related}

- [Command line](cli.md): every other `docsvg` command.
- [SVG for AI prompts](ai.md): checking SVG a model wrote and the MCP server.
- [Showing pages in a web page](web.md): the WebAssembly package.
- [Reading conversion reports](reports.md): the reports beside other outputs.
