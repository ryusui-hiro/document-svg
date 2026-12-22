# Anchors and annotations

`docsvg manifest` describes a converted document so that people and models can point at its parts, and `docsvg annotate` checks, finds, draws and carries those annotations to the next revision, without any model.

Use it when a reviewer marks up drawings, when a model proposes labels that a person accepts or rejects, or when notes must follow a document from one revision to the next. The same contract is in Rust (`document_svg::sdk`), Node.js, WebAssembly and the MCP server.

## Before you begin {#before}

- A `docsvg` newer than 2.3.0 is on your `PATH`. See [Installation](installation.md#cli).
- A document docsvg converts. Source references (cell ids, shape names, sheet cells) exist only for the formats listed in [What an id names](#ids); other formats are located by page geometry.

## Describe a document {#manifest}

```bash
docsvg manifest drawing.pdf --output anchors/drawing
```

```text
indexed 1 page(s), 6 element(s) of drawing.pdf into anchors/drawing (3 files)
```

```text
anchors/drawing/
  manifest.json              the source, the converter, every page
  page-0001.svg              the page, as docsvg draws it
  page-0001.elements.json    every element of the page, in paint order
```

`manifest.json` records:

- `sourceSha256` and `documentId`: which bytes were converted. Pass `--document-id` to keep one id across revisions.
- `converter.version` and `converter.optionsDigest`, which together make `renditionId`: element ids and boxes are comparable only within one rendition.
- For each page: `width`, `height`, `viewBox` and the matrices between [coordinate spaces](#spaces).
- `sourceLocators`: which source references the format's reader recorded, and how many elements carry one.

Each element in `page-NNNN.elements.json` has an `elementId` (the SVG `id`), its `parentId`, `paintOrder`, `role`, `sourceId`, a `bbox` in page points (and a `quad` for turned text and pictures), its page `transform`, whether it is `visible`, its clip, and for text the `text` and its `textRange` in the page text. Text boxes are estimated and marked `approximate`. A text element has `continuesPreviousText: true` when the source drew it as the continuation of the text element before it: the next string of the same PDF `TJ` operator, in the same size and direction, on the same baseline, starting where the previous string ended (between 0.15 of the font size before and 0.05 after). Elements that are merely close or on one line are not marked. Text drawn struck through has `struck`: ranges of the page text, each `by` `line-through` (the source styles the text so) or `stroke` (a separate thin line crosses it at mid height, as a PDF draws a strike: an estimate, by the rule [`docsvg prompt`](llm-input.md) uses). [Grounded answers](grounded-answers.md#checks) do not take a struck number as current.

## Write annotations {#write}

A sidecar holds every annotation of one document. Each annotation targets one page with one or more selectors, alternatives for the same place:

```json
{
  "schemaVersion": "1.0",
  "documentId": "drawing",
  "revision": 1,
  "annotations": [
    {
      "schemaVersion": "1.0",
      "id": "valve-note",
      "target": {
        "documentId": "drawing",
        "pageId": "page-0001",
        "selectors": [
          { "type": "ElementSelector", "id": "pdf-text-1-6" },
          { "type": "TextQuoteSelector", "exact": "Valve V-101" }
        ]
      },
      "body": { "kind": "label", "label": "valve", "comment": "Check the seal." },
      "origin": { "type": "manual", "author": "k.sato" },
      "review": { "status": "accepted" },
      "revision": 1
    }
  ]
}
```

| Selector | Points at |
|---|---|
| `ElementSelector` `id` | One element and what it holds. |
| `SourceSelector` `sourceId` | Every element the reader recorded with that source id: a draw.io cell, a slide shape, `Sheet1!B3`. |
| `RectSelector`, `PolygonSelector`, `PolylineSelector`, `QuadSelector`, `PointSelector` | A region, a line or a point, in the `space` they name. |
| `TextQuoteSelector` `exact`, `prefix`, `suffix` | Text; the prefix and suffix tell repeated text apart. |
| `TextPositionSelector` `start`, `end` | A range of the page text, in code points. |
| `MultiRegionSelector` `selectors` | Several regions that together are the target. |
| `TimeRangeSelector`, `LayerSelector` | Experimental: see [SVG that moves](#media). |

`origin.type` is `manual`, `ai`, `imported` or `rule`. A model's proposal names its `provider`, `model`, `runId` and `promptVersion`, keeps `confidence` as the model gave it, and starts as `needs_review`. The JSON Schemas are in [`schemas/1.0`](https://github.com/ryusui-hiro/document-svg/tree/main/schemas/1.0).

### When a word spans text elements {#split-quote}

A PDF may draw one word in pieces. `TextQuoteSelector.exact` matches the top-level `text` in `page-NNNN.elements.json`, not the visible line. The index separates text elements with a newline in paint order. First check the page, then use the `textRange` of the first and last elements to inspect the exact substring. Offsets count Unicode code points from zero and exclude the end.

For example, if the first two elements are `Val` and `ve` and cover `[0, 6)`, this Python 3 command prints a JSON string:

```bash
python3 -c 'import json,sys; p=json.load(open(sys.argv[1],encoding="utf-8")); print(json.dumps(p["text"][int(sys.argv[2]):int(sys.argv[3])],ensure_ascii=False))' anchors/drawing/page-0001.elements.json 0 6
```

Use the string as `exact`, including the escaped newline:

```json
{ "type": "TextQuoteSelector", "exact": "Val\nve" }
```

For this check, use only that selector in the sidecar above. Set both `documentId` values and `pageId` from the index. `validate` can pass for both `Valve` and `Val\nve`; run `resolve` below to check the match. With just these two elements, the former is `orphaned` and the latter is `resolved`. Do not remove newlines across cells or columns. If the order is wrong for your quote, use the verified element ID or page region instead.

## Check and find annotations {#resolve}

```bash
docsvg annotate validate notes.json --manifest anchors/drawing/manifest.json
docsvg annotate resolve notes.json --manifest anchors/drawing/manifest.json
```

```text
valve-note Resolved on page-0001 at 158.0,284.0 16.2x65.4 pt [pdf-text-1-6]
```

`validate` reports every bad annotation, not only the first: a schema error, a page or element id that is not there, a text range past the end, a region off the page. `resolve` gives each annotation one of:

| Status | Means |
|---|---|
| `resolved` | Found in one place: its box in page points and the elements it covers. |
| `orphaned` | Not found. |
| `ambiguous` | Found in several places (listed as candidates), or its selectors point at different places. |
| `stale` | Made on another revision or rendition: [re-anchor](#reanchor) it first. |
| `invalid`, `unsupported` | Malformed, or a selector this version does not read. |

`docsvg annotate hit-test --manifest … --page page-0001 --x 120 --y 80` lists the elements under a point, topmost first. Both exit with status 1 when something does not resolve, so a script can stop there.

## Coordinate spaces {#spaces}

| `space` | Unit and origin |
|---|---|
| `page-pt` (default) | Points, top-left corner of the page, y down. |
| `normalized` | 0..1 of the page width and height. |
| `svg-user` | The page SVG's user units. |
| `pixel` | Pixels of a drawn page; give `viewport` with the CSS `width`, `height` and `devicePixelRatio` it was taken in, so zoom and HiDPI screens do not move it. |
| `source` | The source's own space: PDF user space (before `/Rotate` and the CropBox), the input SVG's `viewBox` units, DXF drawing units. |

The manifest's `sourceSpace` describes that space for a page. Its `toPage` matrix is the whole conversion to page points. On a PDF page with `/UserUnit` (one user space unit is not 1 pt), `visibleBox` stays in the file's raw coordinates and `unit` stays `"pt"`, a label rather than a conversion factor: an 8.5 × 11 unit page with `/UserUnit 72` has `visibleBox: [0, 0, 8.5, 11]`, `toPage: [72, 0, 0, -72, 0, 792]` and is 612 × 792 pt. Take lengths in points from `toPage` (or from the page's `width` and `height`), not from `visibleBox` and `unit` alone.

```json
{ "type": "PointSelector", "space": "pixel",
  "viewport": { "width": 1440, "height": 1080, "devicePixelRatio": 2 }, "x": 664, "y": 1264 }
```

A round trip through any space comes back within 0.5 pt on the test fixtures, which include a rotated PDF page with a CropBox, an SVG whose `viewBox` does not start at 0,0, and nested transforms.

## Draw and export {#overlay}

```bash
docsvg annotate overlay notes.json --manifest anchors/drawing/manifest.json \
  --page page-0001 --output overlay.svg --compose
docsvg annotate export notes.json --manifest anchors/drawing/manifest.json \
  --format w3c --output notes.w3c.json
```

The overlay is a separate SVG: manual annotations in blue, model proposals in amber, undecided ones dashed. Labels are escaped text. With `--compose` the page is embedded unchanged underneath, so removing the `docsvg-annotations` group gives back the page as drawn.

Exports are `jsonl`, `w3c` (Web Annotation), `coco` and `yolo` (a folder). Each prints what the format cannot hold: COCO and YOLO keep boxes and labels only, and W3C has no selector for element ids or source ids, which are written as `docsvg:` extensions.

## Carry annotations to a new revision {#reanchor}

```bash
docsvg manifest drawing-v2.pdf --output anchors/v2 --document-id drawing
docsvg annotate reanchor notes.json --from anchors/drawing/manifest.json \
  --to anchors/v2/manifest.json --output notes-v2.json
```

```text
valve-note Resolved by text
pump-note Orphaned by none
  what lies in the annotated region changed, so its geometry is not carried over
total-note Ambiguous by text
  text matches 2 places
  candidate on page-0001: pdf-text-1-7
  candidate on page-0001: pdf-text-1-8
```

Each annotation is looked for by the most reliable evidence first: source ids that name one object, element ids that are the source's own with the same text or size, the text, and last the geometry when nothing in the region changed. Resolved annotations are rewritten for the new revision with a `reanchored` record; orphaned and ambiguous ones are kept as they were for a person to place. After a deck was [revised](approval-decks.md#revise-annotations), `--revised DIR` leaves out the annotations that revision applied.

`docsvg annotate merge notes.json --candidates run-2.json --output merged.json` adds a model's re-run without overwriting what a person made or decided: a differing proposal is added beside it with `conflictsWith`.

## What an id names {#ids}

| Format | Source references |
|---|---|
| PDF | The page and the font, image or shading a mark was drawn with. Not used to re-anchor: they name a resource, not a mark. |
| PowerPoint | Shape names and table cells. |
| Excel | Cells (`Sheet1!B3`), ranges and object names. |
| Word | Table cells only. |
| draw.io, Visio | Cell and shape ids. |
| DXF | The layer. |
| SVG input | None: located by geometry. |

## From code and agents {#api}

```js
const { indexDocument, resolveAnnotations, hitTest } = require('document-svg')
const document = await indexDocument('drawing.pdf', { documentId: 'drawing' })
const resolutions = resolveAnnotations(notes, document)
const { hits } = hitTest(document, 'page-0001', 0.5, 0.5, { space: 'normalized' })
```

- **Rust:** `document_svg::sdk::index_path`, `resolve_all`, `hit_test`, `reanchor_all`, `render_overlay`, `export`.
- **Node.js:** `indexDocument`, `validateAnnotations`, `resolveAnnotations`, `hitTest`, `mapPoint`, `renderAnnotationOverlay`, `reanchorAnnotations`, `exportAnnotations`, `mergeAnnotationCandidates`.
- **WebAssembly:** the same, in snake case (`index_document` reads PDF and Office bytes).
- **MCP:** `index_document`, `validate_annotations`, `resolve_annotations`, `hit_test`, `draw_annotations` and `reanchor_annotations`, inside the server's `--root` folders.

## SVG that moves {#media}

```bash
docsvg annotate media scene.svg --start 1 --end 3 --id kite
```

Experimental. For SVG that moves and plays sound as code (Qwen-SVG style), `TimeRangeSelector` and `LayerSelector` anchor to seconds and to the image, language, motion and audio layers. The result lists the captions shown in the range, where the named elements are at its start and end, and what a still preview loses. Motion between the two moments is not sampled and no script is run. A model's timed findings about frames it was shown come in as `TimeRangeSelector` annotations through `docsvg motion findings`: see [Show a model SVG motion as video](video-read.md#findings).

## Measure it {#bench}

```bash
python3 scripts/benchmark-annotations.py
```

Runs `docsvg annotate bench` on `tests/fixtures/sdk`: explicit-id accuracy, coordinate error, re-anchoring outcomes and the unintended-change rate of limited patches. No network or model is used.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Ids belong to one rendition.** A new docsvg version or different options give a new `renditionId`; annotations made on the old one resolve as `stale` until you re-anchor them, even if the source did not change.

> [!WARNING]
> **`@` ids are positions.** An element without an SVG id gets `@0.2.1`, its place in the tree. It does not survive an edit; point at text or a region instead.

> [!WARNING]
> **Text boxes are estimates.** They come from font sizes, not glyph outlines, and are marked `approximate`. Allow a point or two.

> [!WARNING]
> **Ambiguous means ask a person.** The SDK never picks one of several equally good places; neither should the code that calls it.

## Related pages {#related}

- [Command line](cli.md): Every `docsvg` subcommand.
- [SVG for AI prompts](ai.md): `check` and the edit scope a model may change.
- [Node.js](node.md): The Node.js package these functions are in.
- [Keep and find converted files](library.md): The library the agent tools use.
- [Annotation sessions](sessions.md): What an app or MCP host keeps around a viewer: selections, decisions and unsaved changes.
- [Inspection recipes](inspection-recipes.md): Repeat a demonstrated check on documents of the same family.
- [Grounded answers](grounded-answers.md): Check a model's answer claim by claim against the cited pages, quotes and elements.
- [Comparing models' annotations](model-comparison.md): Match several models' annotations by place and show a person only the disagreements.
- [Remarks from a meeting recording](meeting-remarks.md): Turn a model's remarks from a recording into annotations, with the page decided by the frames and the place by the quote.
