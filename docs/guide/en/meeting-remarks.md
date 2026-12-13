# Remarks from a meeting recording

In a design review or an approval meeting, remarks about a deck shared on screen ("this total looks wrong", "the arrow on page 3 is backwards") reach the minutes but not the page they are about. `docsvg annotate import-remarks` turns a model's remark candidates from the recording into annotations on the deck (issue [#436](https://github.com/ryusui-hiro/document-svg/issues/436)): the model listens and watches, and docsvg decides the page and the place itself.

The page comes from the recording's frames, compared with each page's drawing; the place comes from the words the remark quotes, found on that page. The model's page numbers are only compared with that, so a confident wrong page number does not move an annotation. Every annotation is a proposal that needs a person's review (`needs_review`) and is drawn as unconfirmed until someone decides. A remark that the frames and the quote do not confirm is kept without a place, with the reason. docsvg calls no model, sends nothing anywhere and never stores the recording.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- The deck as docsvg reads it: a folder written by `docsvg manifest --output`, or the file itself (see [Anchors and annotations](annotations.md)).
- Stills of the recording (PNG or JPEG) at the seconds you want checked, listed in a frame list (below). docsvg decodes no video; cut the stills with the tool you already use. When the "recording" is an SVG that moves, the folder of [`docsvg motion read`](video-read.md) works as a frame list as it is.
- The model's remark candidates as JSON in the shape of `schemas/1.0/meeting-remarks.schema.json` (print it with `docsvg annotate import-remarks --schema`). How you get them is up to you; send a recording to a model only when you mean to, and only where your organisation allows it.
- The repository's synthetic fixtures in `tests/fixtures/meeting-remarks/` (written by `scripts/generate-meeting-remarks-fixtures.py`): a made-up three-page approval deck in draw.io, an earlier revision of it, a deck whose second and third pages are nearly the same, and fake model responses. `tests/meeting_remarks.rs` draws the frames from the pages.

## Import remarks {#quick}

<!-- tabs -->
### Command line

```bash
# The schema to ask the model for (Structured Outputs, strict)
docsvg annotate import-remarks --schema > meeting-remarks.schema.json

# Decide pages and places; write the annotations, the report and overlays
docsvg annotate import-remarks remarks.json --frames frames.json \
  --manifest anchors/deck/manifest.json \
  --output remarks-annotations.json --report remarks-report.json --overlay remarks-overlay

# Queue them in a session, for a person to approve or reject
docsvg session open --manifest anchors/deck/manifest.json \
  --session-id s-review --level review --output s-review.json
docsvg annotate import-remarks remarks.json --frames frames.json \
  --manifest anchors/deck/manifest.json --session s-review.json --commands queue.json
docsvg session replay s-review.json queue.json \
  --manifest anchors/deck/manifest.json --output s-review.json
```

### Rust

```rust
use document_svg::sdk::{self, remarks, IndexOptions};

let document = sdk::index_path("deck.drawio".as_ref(), &Default::default(), IndexOptions {
    include_svg: true,
    ..IndexOptions::default()
})?;
let svgs: Vec<_> = document.pages.iter().map(|p| p.svg.clone().map(String::into_bytes)).collect();
let pages = remarks::page_images(&document.manifest, &svgs).map_err(anyhow::Error::msg)?;
let candidates: remarks::RemarkCandidates = serde_json::from_slice(&std::fs::read("remarks.json")?)?;
let frames = vec![remarks::RecordingFrame {
    seconds: 55.0,
    image: image::open("frame-055.png")?.to_rgba8(),
    sha256: "…".into(), // of the PNG file
    crop: None,
}];
let report = remarks::import_remarks(&candidates, &document.manifest, &document.indexes(),
                                     &pages, &frames, &candidates.recording.sha256,
                                     &remarks::ImportOptions::default());
for placed in &report.annotated {
    println!("{} on {} at {:?}", placed.remark_id, placed.page_id, placed.document_text);
}
```
<!-- /tabs -->

The frame list names the recording by its SHA-256 and each still by its second, relative to the list's folder:

```json
{
  "schema": "document-svg/recording-frames",
  "schemaVersion": "1.0",
  "recordingSha256": "4c2185cea6bbe306…",
  "frames": [
    {"seconds": 55, "path": "frames/frame-055.png"},
    {"seconds": 135, "path": "frames/frame-135.png", "crop": [45, 159, 704, 402]}
  ]
}
```

On the fixtures (frames drawn by the test) it prints, shortened:

```text
frame 55 s: matched page-0002 (page-0002 0.9453, page-0001 0.4559)
frame 125 s: no_match (page-0002 0.343, page-0001 0.3391)
annotated r-total on page-0002 at "3,448,000 円"
annotated r-claim-mismatch on page-0002 at "配線工事"; the model said page 3; the frame(s) at 62 s show page-0002
unplaced r-not-on-page (quote_not_found): the frames show page-0002; "保守契約" was not found in the indexed text at any normalisation level
unplaced r-no-page (page_not_found): the model named page 7 and the document has 3 page(s); the remark is kept for a person rather than placed by the frames alone
unplaced r-old (stale_revision): made on revision 1e83960e… of the document, which is now 6fae2d52…; import it against that revision, then carry the annotations over with docsvg annotate reanchor
5 of 14 remark(s) annotated on doc-6fae2d52b28e4a84 (2 flagged), 9 kept without a place; 17 frame(s). Every annotation needs a person's review.
```

The exit status is 0 when every remark became an annotation, and 1 when a remark was kept without a place, the candidates were refused or a file could not be read.

## The remark candidates {#candidates}

Every field is required and optional ones are `null`, so the schema can be given to Structured Outputs in strict mode. `document`, `recording` and `origin` are filled in by your app, not the model.

| Field | What it holds |
| --- | --- |
| `document.revision` | The `sourceSha256` of the deck shown in the meeting; `documentId` may be `null` |
| `recording.sha256` | The SHA-256 of the recording file. `--recording FILE` checks it against the file, which is only read to hash it |
| `origin` | `provider`, `model`, `runId`, `promptVersion`; copied to every annotation |
| `remarks[].startSeconds`, `endSeconds` | The stretch of the recording, in seconds from its start |
| `remarks[].summary` | What was said, in a sentence. Not a transcript |
| `remarks[].quote` | The words on the page the remark is about, as shown; `null` when it points at no words |
| `remarks[].pages` | Page numbers from 1 the model thinks were on screen; only compared with the frames |
| `remarks[].observation` | `observed` (heard and seen) or `inferred` (concluded), as an inspection recipe's external step records it |
| `remarks[].revision` | The revision a remark is about, when it is not `document.revision` |
| `remarks[].confidence` | As the model gives it; kept unchanged and not read as a probability |

A prompt that has worked for the shape (no model was run here):

```text
Watch the recording of a review of the attached deck. List every remark about
the deck: when it was made (start and end seconds), what was said in one
sentence, the exact words on the slide it points at (copy them, or null),
which page numbers were on screen, and whether you heard and saw it
(observed) or concluded it (inferred). Do not transcribe the meeting.
```

## How the page is decided {#pages}

Every frame is compared with every page. A screen share shows the page scaled down with margins (and sometimes a speaker beside it), so the frame is cut first: to the `crop` you give, or else to the box of what differs from the colour of its corners. Both are drawn on white and shrunk to 256 pixels on the longest side; the score is the mean of the structure (SSIM) and edge scores that `render_svg` reports against a reference picture, the better of the whole page and the page cut to its content.

| Frame decision | When |
| --- | --- |
| `matched` | one page scores at least `--min-score` (default 0.7) and leads every other page that does by at least `--min-margin` (default 0.05) |
| `ambiguous` | two or more pages score at least `--min-score` within `--min-margin` of each other; none is chosen |
| `no_match` | no page scores `--min-score` |

A remark looks at the frames from `startSeconds - --slack` to `endSeconds + --slack` (default 0). If they show one page, that is the page; an ambiguous frame, or frames that show different pages, hold the remark as `ambiguous_page` with the candidates. On the fixtures a page drawn at 55 to 90 % of the frame's width scores 0.93 to 0.998 against itself and at most 0.61 against the deck's other pages, a desktop with no page at most 0.35, and the two nearly identical pages are 0.002 apart; the defaults come from these numbers only.

If the model named page numbers and the frames show another page, the annotation is still made on the page the frames show, with a `page_claim_mismatch` flag in the report and in its review history. A page number the document does not have stops the remark.

## What is kept without a place {#unplaced}

| `reason` | When |
| --- | --- |
| `invalid`, `duplicate_id`, `outside_recording` | No id or summary, the times backwards, an id used twice, or past `durationSeconds` |
| `stale_revision` | About another revision of the deck: import it against that revision, then `docsvg annotate reanchor` |
| `page_not_found` | The model named a page the deck does not have |
| `no_frame` | No frame in the remark's time: the page is not taken from the model alone |
| `frame_unmatched` | The frames at that time show no page of this revision (another window, another revision) |
| `ambiguous_page` | The frames cannot tell pages apart, or show different pages; `candidates` lists them |
| `no_quote` | The page is decided but the remark quotes nothing; `pageId` says which page |
| `quote_not_found`, `quote_not_on_page`, `quote_ambiguous` | The quote is on no page, on another page (`foundOn`), or twice on the page, looked for as [grounded answers](grounded-answers.md#normalization) look (exact, whitespace, NFKC, hyphenation) |

The report (`schemas/1.0/meeting-remarks-report.schema.json`) keeps every unplaced remark with its summary, quote, times and the frames looked at, and every frame's scores against every page.

## The annotations {#annotations}

Each annotation targets the decided page with a `TextQuoteSelector` (the document's own words with their context) and a `TextPositionSelector`. Its `origin` is `ai` with the provider, model, run id and prompt version, the model's `confidence` as given, and evidence:

```json
{"kind": "media_time_range", "mediaSha256": "4c2185cea6bbe306…",
 "startSeconds": 52, "endSeconds": 58,
 "note": "the stretch of the recording the model gave for this remark; …"}
```

then one `frame` evidence per frame that decided the page (its second, hash and scores) and the `text` found. `media_time_range` is a new evidence kind of `schemas/1.0/annotation.schema.json`; `docsvg annotate validate` requires its hash and times. Neither the recording, a frame nor a transcript is written into the sidecar. `--into SIDECAR` adds the annotations to an existing sidecar of the same revision without overwriting what a person made or decided.

Every annotation is `needs_review`. In the default drawing (`docsvg annotate overlay`, `draw_annotations`, `--overlay`) an annotation no person has decided on is dashed, its label ends with `(unconfirmed)` and its group carries `data-review-status`; COCO and YOLO exports, which have no review state, warn which annotations are unconfirmed. A person approves or rejects in the [session](sessions.md); for the next revision of the deck, `docsvg annotate reanchor` carries them over.

## Not verified {#unverified}

No model was run and no real recording was used. These are open:

- How long or large a recording a video-reading model accepts (the provider documents per-image and per-audio limits, not one for a whole recording).
- Whether video reading (for example GPT-6.3 Astra's `video_read`) and Structured Outputs work in the same request.
- How well a model tells speakers apart, and how precise its seconds are.
- Whether the similarity is enough on real screen shares: video compression, a cursor, application toolbars, slide transitions and animation were not in the synthetic frames, and the thresholds were chosen on them only.
- Whether your organisation allows sending a recording to an outside API. docsvg sends nothing; do it only when a person explicitly runs it.

## Pitfalls {#pitfalls}

> [!WARNING]
> An annotation says that a frame at the remark's time shows the page and the quoted words are on it. It does not say the model heard the remark right or that the remark is correct. Review every one.

> [!WARNING]
> Frames with a speaker tile, a toolbar or another window beside the slide are cut to everything that differs from the corners, and then match nothing. Give `crop` for those frames.

> [!WARNING]
> Two pages that look alike stay `ambiguous` however many frames you give; docsvg does not pick one by the quote. Tell them apart in the deck, or place those remarks by hand.

> [!WARNING]
> Lowering `--min-margin` or `--min-score` turns held remarks into annotations on a guess. Change them only after looking at the scores in the report for your own recordings.

## Related pages {#related}

- [Anchors and annotations](annotations.md): sidecars, selectors, overlays and re-anchoring.
- [Annotation sessions](sessions.md): where a person approves or rejects the proposals.
- [Grounded answers](grounded-answers.md): the quote normalisation used to find the words.
- [Show a model SVG motion as video](video-read.md): frames of an SVG that moves for a video reader.
- [Features at a glance](capabilities.md): the `meeting_remarks` operation in each runtime.
