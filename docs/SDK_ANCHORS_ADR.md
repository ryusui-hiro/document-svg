# ADR 0001: Anchors and annotations on converted documents

- Status: accepted (schema 1.0)
- Issue: #120
- Code: `src/sdk/` (Rust), `docsvg manifest` and `docsvg annotate` (CLI), the
  MCP tools `index_document`, `validate_annotations`, `resolve_annotations`,
  `hit_test`, `draw_annotations` and `reanchor_annotations`, and the Node.js and
  WebAssembly bindings
- Schemas: `schemas/1.0/manifest.schema.json`, `element-index.schema.json`,
  `selector.schema.json`, `annotation.schema.json`
- Fixtures: `tests/fixtures/sdk/` (written by `scripts/generate-sdk-fixtures.py`)

## Context

People and models both want to point at parts of a converted document: "this
cell", "this valve", "this paragraph", "this region of the drawing". The SVG
pages docsvg writes are a good surface for that, but only if three things are
fixed in writing: which coordinates a selector uses, what an id names and for
how long, and what the SDK promises and does not. Later work (sessions,
recipes, masks, a workspace) builds on the same contract, so it is versioned
from the start.

## Decision

### Coordinate spaces

Every geometric selector names its space; the default is `page-pt`.

| Space | Unit and origin | Use |
|---|---|---|
| `page-pt` | Points (1/72 in), top-left corner of the page, y down | The canonical space. Boxes in the element index and every resolution are in it. |
| `normalized` | 0..1 of the page width and height, top-left, y down | Model output that does not know the page size; vision models. |
| `svg-user` | The page SVG's user units | Clicks on the SVG as written. docsvg writes `viewBox="0 0 w h"` in points, so today this equals `page-pt`; the manifest carries the matrix (`transforms.svgUserToPage`) so that stays true if it ever changes. |
| `pixel` | CSS pixels times the device pixel ratio of a drawn page, top-left | Clicks in a viewer. The selector carries the `viewport` (`width`, `height`, `devicePixelRatio`) it was taken in, so zoom and HiDPI screens do not move it. |
| `source` | The source's own space | PDF user space (y up, before `/Rotate` and CropBox), SVG user units under the input's `viewBox`, DXF drawing units (y up). Only for pages whose manifest has a `sourceSpace`; others are refused, not guessed. |

Matrices are `[a, b, c, d, e, f]`, mapping `(x, y)` to
`(a*x + c*y + e, b*x + d*y + f)`, the same as SVG and PDF. The manifest
records `pageToNormalized`, `svgUserToPage` and `sourceSpace.toPage` per
page; the SDK inverts them. A round trip page → any space → page is held to
0.5 pt on the fixtures (it is exact to floating point in practice), and
boxes given in each source's space land within 0.5 pt of where the converter
drew them: a PDF page with a CropBox and `/Rotate 90` under nested `cm`
transforms, an SVG whose `viewBox` starts at 100,50 under nested group
transforms, a DXF line in model space.

#### `sourceSpace` on PDF pages with `/UserUnit` (#548)

A PDF page may set `/UserUnit`, the size of one user space unit in points
(default 1). On such a page the manifest stays as it has always been written:

- `sourceSpace.visibleBox` is the visible box in **raw** user space
  coordinates, as the file's MediaBox and CropBox give it. It is not scaled
  by `/UserUnit` and not rotated. A page of 8.5 × 11 units with `/UserUnit 72`
  has `visibleBox: [0, 0, 8.5, 11]` and is 612 × 792 pt.
- `sourceSpace.unit` is `"pt"` for every PDF. It names the user space unit
  before `/UserUnit`; it is a label, not a conversion factor, and one source
  coordinate is 1 pt only when the page has no `/UserUnit`.
- `sourceSpace.toPage` is the whole mapping from raw source coordinates to
  page points: the `/UserUnit` scale, the `/Rotate` turn, the flip to y down
  and the box origin. It takes the corners of `visibleBox` to the corners of
  the page (`width` × `height`, in points), and `sqrt(|a·d − b·c|)` is the
  number of points in one source unit. For the page above it is
  `[72, 0, 0, -72, 0, 792]`.

So a length read off `visibleBox` is in points only after it has gone through
`toPage` (or `mapPoint` / `space_to_page` with `source`); the page's own
`width` and `height` are already in points.

Compatibility decision: no serialized field changes. `unit` is not relabelled
(a manifest written before and after this decision is the same bytes, and a
client comparing `unit` keeps working), `visibleBox` is not rescaled (source
selectors and stored annotations are in raw coordinates), and no scale field
is added: it would repeat what `toPage` already states exactly and could
disagree with it, and `toPage` also covers the rotation a single number
cannot. If a later schema version wants a unit that is always the size of
one coordinate, it must be a new field or a new schema version, never a new
meaning for `unit` in 1.0. `tests/sdk.rs` holds this on synthetic pages: the
original shape (8.5 × 11 units of 72 pt), the same page in the default unit,
and rotated pages cropped away from the origin, each with source →
normalized → source round trips through the JSON functions the bindings call.

Text positions count Unicode code points in the page text, which is each
text run joined by a newline in paint order. Text boxes are estimated from
font sizes and advances, not glyph outlines, and are marked `approximate`.

### Three identities

- **Source identity**: `sourceSha256` of the input bytes, plus a `documentId`
  chosen by the caller (default `doc-` and the first 16 hex digits of the
  hash). Two revisions of a document share a `documentId` and differ in
  `sourceSha256`.
- **Display identity**: `renditionId`, a hash of the source hash, the
  docsvg version and the digest of the options that change the drawing.
  Element ids and boxes are only comparable within one rendition. An
  element id is the SVG `id` when it is unique on the page, which docsvg
  derives from the source where the reader has one (a draw.io cell, a
  PowerPoint shape, a sheet cell) and from paint order otherwise
  (`pdf-text-1-4`). Elements without an id get a positional `@0.2.1`
  (child indices), which never survives an edit.
- **Annotation identity**: the annotation `id`, unique in a sidecar, with a
  `revision` that starts at 1 and grows with every change, and the
  sidecar's own `revision` that grows with every write. A write names the
  revision it was based on and is refused if the sidecar moved on.

Source locators (`locator` on an element) are recorded only where a reader
has them: PDF page and resource, PowerPoint shape and table cell, sheet cell
and range, Word table cell, draw.io cell, Visio shape, DXF layer. Everything
else is located by page geometry, and the manifest's `sourceLocators` says
which granularity a format has. PDF source ids name the font or object a
mark was drawn with, not the mark, so they are never used to re-anchor.

### Provenance and review in one contract

`origin.type` is `manual`, `ai`, `imported` or `rule`; a model's proposal
names its `provider`, `model`, `runId` and `promptVersion`, and a re-run
names what it re-runs (`rerunOf`). `confidence` is kept as the producer gave
it and is not treated as a probability. `review.status` is `proposed`,
`needs_review`, `accepted`, `corrected` or `rejected`, with a history.
Merging a re-run never overwrites what a person made or decided: a differing
proposal is added beside it as `<id>~<runId>` with `conflictsWith`, and the
merge report lists it.

### Resolution and re-anchoring

Resolution is deterministic and needs no model. Each selector resolves to
`resolved`, `orphaned` (nothing there), `ambiguous` (several equally good
places, listed as candidates), `invalid`, or `unsupported` (an extension or
experimental selector). Alternative selectors of one target that land in
different places make the annotation `ambiguous`. An annotation made on
another source revision or rendition is `stale` until re-anchored.

Re-anchoring looks for what the annotation pointed at on the new revision by
the most reliable evidence first: source ids that name one object, element
ids that are the source's own (same kind, same text or size), the text
(with prefix and suffix), and last the geometry, only when nothing in the
region changed. The first evidence that finds exactly one place wins; if it
finds several the result is `ambiguous`; if none finds anything it is
`orphaned`. Pure geometry is never moved on a hunch.

## Responsibility boundaries

The SDK:

- describes pages and elements, resolves, hit-tests, validates, re-anchors,
  draws overlays and exports, deterministically and offline;
- never edits the source or the page SVG: overlays are separate SVG (or the
  page embedded unchanged as a picture under one group);
- never calls a model, and treats model output as proposals that need review.

It does not:

- reconstruct Office semantics, read text the converter did not draw, or
  promise glyph-accurate text boxes;
- decide which of several ambiguous places is meant;
- keep an annotation store, sessions or permissions (later work);
- guarantee that W3C, COCO or YOLO exports hold everything: each export lists
  what it dropped.

## Experimental: time and layer selectors

`TimeRangeSelector` and `LayerSelector` anchor to moments and layers (image,
language, motion, audio) of SVG that moves and plays sound as code, as in
Qwen-SVG. They resolve against the SVG with `sdk::media` (native builds),
which lists captions in the range, measures named elements on still frames
at its start and end without running scripts, and reports what a static
preview loses. Their shape may change in a minor release.

## Consequences

- Schema 1.x readers ignore fields they do not know; a 2.0 sidecar is refused.
- Changing the converter changes `renditionId`, so annotations made on an old
  rendition need `reanchor`, even when the source did not change.
- `tests/fixtures/sdk/expected` pins manifests, element indexes, resolutions
  and re-anchoring results; a change to them is a visible diff.
- `docsvg annotate bench` measures explicit-id accuracy, coordinate error,
  re-anchoring outcomes and the unintended-change rate of limited patches on
  the fixtures, with no network and no model.
