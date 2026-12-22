# Layered assets from a picture

docsvg turns one picture, such as a poster or an icon a model generated, into an editable layered asset: the words as text, the product and decorations as transparent pictures or vector parts, the background as its own layer. Move, hide, recolour or re-word one part, take one part out on its own, and export SVG, PNG or Office.

The layers live in a JSON layer document that refers to the source picture by its hash and never changes it. Each layer says where it came from: from the source document's own groups, inferred by a model or a rule, painted in, or traced. Every export says which layers stay pictures; a PNG placed in SVG is never called vectorized.

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- A source: an SVG or a document with its own groups, or a PNG or JPEG picture.
- To split a flat picture into text, background and decoration layers you need an adapter: a model, matting and inpainting pipeline that runs outside docsvg and writes a layer document. The built-in `fake` adapter splits by colour offline, for trying the path and for tests.
- The schema, to write or check layer documents: `docsvg layered schema` prints `schemas/layer-asset-1.0.schema.json`.

## Edit a promo picture {#quick}

The repository's fixtures (`tests/fixtures/layered/`) hold a flat icon and a promo picture with a few words, each with a layer document written as a stand-in for an adapter's answer:

```bash
docsvg layered validate promo.layers.json
docsvg layered preview promo.layers.json --output preview
docsvg layered edit promo.layers.json --output sale/sale.layers.json --text price="¥2,480" --recolor title=#ffd166
docsvg layered extract promo.layers.json --id badge --fit --output badge.svg --png badge.png
docsvg layered export promo.layers.json --output promo.pptx --json
```

`preview` writes `preview.png`, the source on the left and the composed layers on the right over a checkerboard that shows transparency, with how alike they look:

```text
wrote preview/preview.png (source | layers, 688 × 224)
promo.layers.json: looks like the source: pixels 1.000, structure 1.000, edges 1.000
promo.layers.json: stays a picture (not vectorized): background, product
promo.layers.json: note: 2 layer(s) stay pictures and are not vectorized: background, product
promo.layers.json: note: the layer structure was inferred by an adapter; it is not the designer's own layers
```

## The layer document {#format}

```json
{
  "layerAsset": "1.0",
  "canvas": {"width": 320, "height": 180},
  "source": {"href": "promo.png", "sha256": "…", "width": 320, "height": 180, "mediaType": "image/png", "kind": "flat-image"},
  "run": {"adapter": "my-pipeline", "model": "…", "modelVersion": "…", "date": "2026-12-12", "settings": {"seed": 7}},
  "structure": "inferred",
  "assets": {
    "background": {"kind": "raster", "href": "background.png", "role": "inpainted",
                   "generatedRegions": [{"x": 176, "y": 12, "width": 136, "height": 150}]},
    "product": {"kind": "raster", "href": "product.png", "role": "matte"},
    "badge": {"kind": "svg", "href": "badge.svg", "role": "generated"}
  },
  "layers": [
    {"id": "background", "kind": "image", "asset": "background"},
    {"id": "price", "kind": "text", "text": {"content": "¥1,980", "x": 20, "y": 84,
      "font": {"family": "Noto Sans JP, sans-serif", "size": 24}, "fill": "#ffd166",
      "recognition": {"confidence": 0.62, "alternatives": ["¥1.980"]}}},
    {"id": "product", "kind": "image", "asset": "product", "x": 210, "y": 30},
    {"id": "badge", "kind": "svg", "asset": "badge", "transform": [0.978, -0.208, 0.208, 0.978, 190.8, 20.4]},
    {"id": "cta", "kind": "group", "transform": [1, 0, 0, 1, 20, 118], "opacity": 0.95, "children": [
      {"id": "button", "kind": "path", "paths": [{"d": "M8 0H112…Z", "fill": "#ef476f"}]}
    ]}
  ],
  "inference": {"splits": [{"layers": ["product", "background"], "confidence": 0.7, "reason": "matted out, background painted in"}]}
}
```

| Part | What it holds |
|---|---|
| `canvas` | The size in canvas units; for a raster source one unit is one source pixel. |
| `source` | The picture the layers were made from: hash, size, type, and whether it is a flat picture or has its own structure. It is read, never written. |
| `run` | The adapter, model, model version, date and settings, so a result can be reproduced and compared. |
| `structure` | `source-derived`, `inferred`, `authored` or `flat`. |
| `assets` | RGBA pictures (`raster`, PNG or JPEG) and SVG fragments (`svg`), by id, each with a role: `source`, `matte`, `inpainted`, `generated`, `authored` or `derived`. An inpainted background is its own asset and lists the regions that were painted in. |
| `layers` | Paint order: the first layer is at the bottom. Each has an id, a `kind` (`image`, `text`, `path`, `svg`, `group`), and optionally `transform` (an SVG matrix), `opacity`, `visible`, `clip` (path data in the layer's units), `mask` (a raster whose alpha or luminance shows the layer) and `provenance`. |
| `inference` | Splits the adapter made and how sure it is, and its notes. |

Composed SVG gives every layer a `<g>` with the layer's id, so motion or a script can find it later. Ids inside an SVG fragment are prefixed with the layer id (`badge--glow`), so two fragments that use the same ids never draw each other's gradients.

## Where the structure came from {#structure}

Three capabilities are kept apart and labelled apart:

| Capability | Command | Structure | What it means |
|---|---|---|---|
| Take the source's own groups | `docsvg layered import logo.svg` or `deck.pptx` | `source-derived` | Each element of the SVG becomes a layer; a `<g>` that only places its content (id, transform, opacity) becomes a group of layers, one that styles its content stays one part. A document is drawn by the converter first, so its groups are the converter's drawing of the shapes, not the editing application's layers. |
| Infer parts of a flat picture | an adapter, or `import poster.png --adapter fake` | `inferred` | A guess. Never presented as the designer's layers. |
| Trace pixels into outlines | `edit --trace ID` | the layer's provenance becomes `traced` | The crate's raster tracer follows a matte's alpha. Approximate: soft edges become a hard outline and the colours one average colour. |

Without an adapter a PNG or JPEG imports as one picture layer (`flat`). An adapter's answer that calls a flat picture's structure source-derived is refused.

## Checks {#checks}

`docsvg layered validate` reports each finding with a code, a JSON Pointer and the reason, and exits with status 1 on errors. SVG fragments go through the same checks as every SVG docsvg reads, so nothing can run or be fetched:

| Code | When |
|---|---|
| `malformed-xml` | A fragment is not well-formed XML. |
| `external-reference` | An asset path is a URL, absolute or leaves the document's folder, or a fragment refers to anything outside itself. Nothing is fetched. |
| `svg-refused` | A fragment holds a script, foreign content, an event handler, animation or an entity declaration. |
| `undefined-asset` | A layer or mask names an asset that is not in `assets`. |
| `undefined-reference` | A fragment uses `url(#id)` or `href="#id"` it does not define: a part has to carry its own gradients and clips. |
| `fragment-style` | A fragment has a `<style>` sheet, which would restyle every other layer once composed. |
| `source-modified`, `source-hash` | An asset that is the source file is given another role, or the source is not the picture the layers were made from. |
| `asset-hash`, `asset-kind`, `asset-unreadable` | An asset does not have its recorded hash, is the wrong kind, or cannot be read. |
| `duplicate-id`, `invalid-id`, `kind-fields`, `invalid-number`, `invalid-color`, `invalid-path`, `undefined-layer`, `limit` | The document itself. |

Nothing is composed, previewed or exported from a document with errors.

## Edit {#edit}

Edits apply to a copy, in order, all or none:

```bash
docsvg layered edit promo.layers.json --output sale/sale.layers.json \
  --text price="¥2,480" --recolor badge=#ef476f=#118ab2 --move product=-10,0 --hide cta
```

- `--move ID=DX,DY` moves a layer in its parent's units.
- `--hide ID` and `--show ID`.
- `--recolor ID=TO` or `ID=FROM=TO` changes paint in text, paths and SVG fragments; in a picture it changes the pixels of that colour and keeps their alpha. A changed picture or fragment becomes a new asset (`badge.edited`, `derivedFrom: badge`); the original stays for every other layer.
- `--text ID=TEXT` replaces the words of a text layer and marks it edited.
- `--trace ID` traces a picture layer's matte into a path layer.
- `--edits FILE.json` reads the same as JSON: `[{"op": "replaceText", "id": "price", "text": "¥2,480"}]`.

`edit` writes the new document and copies every asset it needs beside it; an existing file with other bytes is never overwritten. The same edits work on `preview`, `extract` and `export` for one run.

## Extract one part {#extract}

`docsvg layered extract DOC --id ID --output part.svg` writes one layer as a self-contained SVG: the layer and its children, inside the transforms, opacity, clips and masks of the groups that hold it, with every picture embedded and every gradient and clip it uses. It draws alone exactly as it draws in place. `--fit` crops it to its bounds; `--png` also draws it.

## Export {#export}

`docsvg layered export DOC --output FILE` picks the format from the extension, never overwrites a file, and reports what stays a picture:

| Format | Text | Vector parts | Pictures (RGBA, inpainted backgrounds) |
|---|---|---|---|
| SVG | Live text | Paths and fragments | Embedded PNG or JPEG: listed under `picture_layers`, never vectorized |
| PNG | Pixels | Pixels | Pixels: the whole file is a picture |
| PPTX, DOCX, XLSX, draw.io | Text boxes, through `reverse --editable` | Shapes where the drawing allows | Picture objects |
| PDF | Text | Vector art | Pictures |

`--json` gives the per-layer report (`drawn_as`: `text`, `vector`, `picture` or `vector-with-pictures`), `fully_vectorized`, `picture_layers`, the Office summary of text boxes, shapes and pictures, and the review below. Office output is rebuilt from the composed SVG; it does not hold the layers as the source application would.

## Review {#review}

`docsvg layered review DOC` returns what an app should show a person before the layers are trusted:

- `low_confidence_text`: text recognised below the threshold (`--threshold`, default 0.8), with the alternatives.
- `unresolved_fonts`: text whose first font family no installed face provides, with the family drawn instead.
- `inferred_layers` and `inferred_splits`: parts an adapter separated, with confidence.
- `generated`: assets a model painted in, with their regions.

The same review is part of `validate --json`, `preview` and every export report.

## Adapters {#adapters}

Text recognition, matting, inpainting and candidate selection run outside docsvg, behind the `LayerAdapter` interface. The core checks every answer: `adapter::propose` parses the document, reads its files from memory, validates it like any other, checks that it records the source it was given by hash, and refuses a flat picture's structure called source-derived. `RecordedAdapter` replays a saved answer, such as a live model's output kept for comparison.

`FakeAdapter` needs no model: it splits a picture by colour into RGBA mattes, fills the background in under them row by row (recorded as painted-in regions), marks every part inferred with a confidence and reads no text.

```bash
docsvg layered import poster.png --output poster --adapter fake
docsvg layered preview poster/layers.json --output poster/preview
```

## Measure a model {#evaluate}

`docsvg layered evaluate` keeps four measures apart and never folds one into another:

| Measure | How | Needs |
|---|---|---|
| Visual match | Pixel, structure and edge similarity of the composed layers with the source | The source picture |
| Layer separation | For each layer of a reference decomposition, the best intersection over union of opaque pixels among the candidate's layers | `--reference` |
| Text accuracy | One minus the edit distance over the expected length, per reference text layer | `--reference` |
| Editing time | Seconds a person spent fixing the result, measured by the host | `--editing-seconds` |

Tests and CI run on the fixtures and the fake adapter, with no paid API, network or model download. Comparing live models is opt-in and outside CI:

1. Run each model on the same pictures outside docsvg and save each answer as a layer document whose `run` names the adapter, `model`, `modelVersion`, `date` and `settings`.
2. Write a reference decomposition of each picture by hand.
3. `docsvg layered validate` each answer and keep the failures with their codes: they are results too.
4. `docsvg layered evaluate answer/layers.json --reference reference.layers.json --editing-seconds 95 --output record.json` for each, after a person has fixed it in your app and timed it.
5. Keep the records with the pictures. Report each measure on its own; do not assume what a model achieves before measuring it.

## Limits {#limits}

Documents up to 4 MiB, 1,000 layers nested up to 16 deep, assets up to 32 MiB each and 128 MiB together, a canvas up to 16,384 units a side, drawings up to 40 million pixels and text up to 10,000 characters. The fake adapter reads up to 4 million pixels. In Rust, `Limits` sets them.

## From Rust and over MCP {#api}

```rust
use document_svg::layered::{self, Edit, LayeredAsset, Limits};

let limits = Limits::default();
let asset = LayeredAsset::open(std::path::Path::new("promo.layers.json"), &limits)?;
assert!(asset.validate(&limits).ok());
let (edited, notes) = layered::apply(&asset, &[Edit::ReplaceText { id: "price".into(), text: "¥2,480".into() }], &limits)?;
let composition = layered::compose(&edited, &limits)?;          // .svg, .picture_layers, .fully_vectorized
let part = layered::extract(&edited, "badge", true, &limits)?;  // self-contained SVG
let report = layered::export(&edited, std::path::Path::new("promo.pptx"), None, 1.0, &limits)?;
let review = layered::review(&edited, layered::DEFAULT_REVIEW_THRESHOLD);
```

Over MCP, the `layered_asset` tool takes `action` (`validate`, `review`, `preview`, `extract` or `export`), the document as `path` or `document`, and `edits`. It returns the preview as an image, extracted parts and SVG as text, and writes Office, PDF or other files only to a new `output` inside the server's folders.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Inferred is not the designer's.** A model's layers are a guess at the parts of a flat picture. Show `review` to a person, and never present inferred structure as the original file's layers.

> [!WARNING]
> **A picture in SVG is still a picture.** An RGBA matte or an inpainted background placed in SVG or PPTX stays pixels. Read `picture_layers`; trace a part only when an approximate outline is good enough.

> [!WARNING]
> **Fonts come from where it is drawn.** Text is drawn with the fonts installed there. Read `unresolved_fonts`, and install the font (such as Noto Sans CJK for Japanese) before comparing pictures.

> [!WARNING]
> **Painted-in pixels are invented.** An inpainted background shows what a model guessed was behind a part. Its `generatedRegions` say where.

## Related pages {#related}

- [Draw only the missing lines again](redraw.md): a photograph of the sheet compared with the plan.
- [Motion for SVG assets](motion.md): Making the parts move by their layer ids.
- [Images to SVG](images.md): Tracing pictures into SVG with the raster tracer.
- [PDF and Office documents](office.md): What `reverse --editable` rebuilds in PPTX, DOCX and XLSX.
- [SVG for AI prompts](ai.md): Checking and drawing SVG that a model wrote.
