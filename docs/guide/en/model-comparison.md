# Comparing models' annotations

`docsvg annotate compare` lines up what several models (or people) said about the same document and shows a person only where they differ (issue [#441](https://github.com/ryusui-hiro/document-svg/issues/441)). Give it two or more annotation sidecars or grounded answers; it resolves each one on the revision you have, matches them by place, and sorts every place into `agree`, `disagree` or `only_in`, with what did not resolve and what was made on another revision set apart.

Nothing is decided for you. There is no majority vote: two models saying `error` against one saying `ok` is a disagreement, not an error. `agree` means the inputs say the same thing about the same place, not that it is right. Only `disagree` and `only_in` go to the review queue, as undecided proposals, and the decision stays with the person in the [session](sessions.md).

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- The document as docsvg reads it: a folder written by `docsvg manifest --output`, or the file itself (see [Anchors and annotations](annotations.md)).
- Two or more inputs for that document: annotation sidecars (`schemas/1.0/annotation.schema.json`) whose `origin` names the provider, model and run, or grounded answers (see [Grounded answers](grounded-answers.md)). How they were produced does not matter; docsvg calls no model.
- The repository's hand-written fixtures in `tests/fixtures/annotation-compare/`: three fake models' sidecars on the made-up estimate of `tests/fixtures/grounding/`, one made on its second revision, and two fake grounded answers.

## Compare two models {#quick}

<!-- tabs -->
### Command line

```bash
docsvg annotate compare model-a.json model-b.json --input estimate-v1.md

# Write the report, the review queue and a colour-coded overlay per page
docsvg annotate compare model-a.json model-b.json model-c.json \
  --manifest anchors/estimate/manifest.json \
  --report comparison.json --review review.json --overlay compare-overlay

# Queue the disagreements in a session, for a person to decide
docsvg session open --manifest anchors/estimate/manifest.json \
  --session-id s-1 --level review --output s-1.json
docsvg annotate compare model-a.json model-b.json \
  --manifest anchors/estimate/manifest.json --session s-1.json --commands queue.json
docsvg session replay s-1.json queue.json \
  --manifest anchors/estimate/manifest.json --output s-1.json
```

### Rust

```rust
use document_svg::sdk::{self, compare, IndexOptions};

let document = sdk::index_path("estimate-v1.md".as_ref(), &Default::default(), IndexOptions {
    document_id: Some("fixture-estimate".into()),
    ..IndexOptions::default()
})?;
let inputs = ["model-a.json", "model-b.json"].map(|name| compare::CompareInput {
    name: name.into(),
    value: serde_json::from_slice(&std::fs::read(name).unwrap()).unwrap(),
});
let report = compare::compare(&inputs, &document.manifest, &document.indexes(),
                              &compare::CompareOptions::default())
    .map_err(anyhow::Error::msg)?;
for finding in &report.disagree {
    println!("{} on {}: {} items", finding.id, finding.page_id, finding.items.len());
}
let queue = compare::review_set(&report); // undecided proposals
```

### MCP

```json
{"name": "compare_annotations",
 "arguments": {"sidecar_paths": ["model-a.json", "model-b.json"],
               "input": "estimate-v1.md", "review": true, "page": "page-0001"}}
```
<!-- /tabs -->

On the fixtures `model-a.json` and `model-b.json` it prints:

```text
input 1: model-a.json (fixture/fake-model-a/run-a)
input 2: model-b.json (fixture/fake-model-b/run-b)
disagree cmp-f00b9bdc7601220f on page-0001 (mismatch)
  input 1 commissioning [fake-model-a]: {"label":"ok","value":null}
  input 2 b3 [fake-model-b]: {"label":"error","value":null}
only_in cmp-10969b38c38be55f on page-0001, nothing from input 2
  input 1 delivery [fake-model-a]: {"label":"ok","value":null} at "受注後４５日以内"
...
agree cmp-2ac7f0c9c1936083 on page-0001 (normalized)
  input 1 unit-price [fake-model-a]: {"label":"price","value":"1,200"} at "1,200 円"
  input 2 b1 [fake-model-b]: {"label":"Price","value":1200} at "1,200 円"
unresolved: input 1 lump-sum (ambiguous): "1 式" occurs 2 times on page-0001; add a prefix or suffix
unresolved: input 2 b6 (orphaned): "有効期限は発行日から６０日間" is not in the text of page-0001
set apart: input 1 old-revision: made on revision 29eac787… of the source, not b952dadf…; carry it over with docsvg annotate reanchor (reanchor_annotations) and compare again
2 agree, 1 disagree, 4 only in some inputs, 2 unresolved, 1 set apart; 2 of 2 input(s) compared on fixture-estimate; 6 item(s) for review.
```

The exit status is 0 when everything agrees, and 1 when something is left for a person (a disagreement, a one-sided finding, an unresolved annotation or something set apart) or a file could not be read; the error says which.

## How places are matched {#matching}

Every annotation is resolved with the annotation resolver, so a quote, an element id and a box around the same cell can meet. Two items of different inputs on the same page are the same place when, in this order:

| Method | When |
| --- | --- |
| `text` | both have a text range (quotes, text positions, text elements) and the ranges share at least `--text-overlap` of their characters (shared over either, default 0.5). When both have text, this alone decides: two phrases of one paragraph are two places, not one element |
| `element` | otherwise, both name the same set of elements (an element id, or a box around exactly that element) |
| `region` | otherwise, their boxes overlap by at least `--iou` (intersection over union, default 0.5) |

A finding holds at most one item per input, and every two of its items match: a chain of neighbours never joins two places that do not overlap. The defaults come from the fixtures, where the same place in two models' hands overlaps by 0.56 to 1 and different places by nothing; documents with tighter or looser layouts may need other values. `pairs` in the report gives the method and the overlap of every matched pair.

## How statements are compared {#statements}

What an item says is its `label` and `value`; when it has neither, its `comment`. Its `kind` is not compared. A grounded answer's claim says its `values` (numbers with units), or else its text; its grounding status is not part of it.

| `statement` | When |
| --- | --- |
| `exact` | the same JSON |
| `normalized` | the same after Unicode NFKC, the whitespace rule of [grounded answers](grounded-answers.md#normalization), lower case and no trailing punctuation; text that is a number once `,` and `_` are removed is that number (`"1,200"` is `1200`) |
| `mismatch` | anything else |

Then the finding is:

| Group | When |
| --- | --- |
| `agree` | every compared input has an item there and the statements are `exact` or `normalized` |
| `disagree` | two or more items and a `mismatch` |
| `only_in` | some compared inputs have nothing there (`missing` lists them) |

Annotations that resolve `orphaned`, `ambiguous`, `invalid` or `unsupported`, and claims that fail verification, are `unresolved` with the reason. A whole input, or one annotation, made for another document, on another revision (`sourceSha256`) or another rendition is in `setApart` with the reason; carry it over with `docsvg annotate reanchor` first. A second input with the same JSON is set apart as a `duplicate`.

## The report and the review queue {#report}

The report (`schemas/1.0/annotation-comparison.schema.json`) lists the inputs, numbered in the order of the SHA-256 of their JSON, so the order you give them in does not change a byte of it. Every item keeps the input's `origin` (provider, model, run id), its selectors and body, its box, elements, text range and the document's own words there. Finding ids are `cmp-` and 16 hex digits of the page and the items' inputs and annotation ids; nothing is read from a clock.

`--review` (`review` in MCP, `review_set` in Rust) writes the queue as an annotation sidecar: one undecided proposal (`needs_review`) per `disagree` and `only_in` item, with its origin, and for a disagreement `conflictsWith` naming the other side. `--session` with `--commands` (`session` in MCP, `review_commands` in Rust) writes `propose` commands for the session's current revision and display; `docsvg session replay` applies them, and a person approves or rejects in the session. A proposal never overwrites what a person made or decided, so comparing and queueing again keeps every decision. `--overlay DIR` draws each page with findings: `agree` green, `disagree` red, `only_in` dark yellow, all dashed because none is decided.

## Pitfalls {#pitfalls}

> [!WARNING]
> `agree` is not "right". Two models can agree on the same wrong reading. A model that is confidently wrong shows up only where another model says something else, and only if that other model looked at the same place.

> [!WARNING]
> Statements are compared as strings and numbers. A label with another spelling (`error` and `ng`) or a comment in other words is a disagreement for a person to read, not a judgement that one of them is wrong. When labels and values are present, comments are not compared.

> [!WARNING]
> Inputs on another revision are set apart, not carried over. Re-anchor them (`docsvg annotate reanchor`) and compare again; mixing revisions would compare different words at the same coordinates.

> [!WARNING]
> The thresholds were chosen on the repository's fixtures only. How often real models agree, and which thresholds suit other kinds of document, has not been measured here: no model was run.

## Related pages {#related}

- [Anchors and annotations](annotations.md): sidecars, selectors, resolution, overlays and re-anchoring.
- [Grounded answers](grounded-answers.md): claims with citations, verified before they are compared.
- [Annotation sessions](sessions.md): the review queue and the person's decisions.
- [Features at a glance](capabilities.md): the `annotation_compare` operation in each runtime.
