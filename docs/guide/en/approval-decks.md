# Approval decks

`docsvg compose deck` turns an approval request (稟議) into slides a model only lays out: the model writes each page as a [visual spec](compose.md), docsvg measures it, sends back what to fix with a picture of the page, and when every page passes writes one editable PowerPoint, a PDF and the pages as SVG and PNG (issue [#438](https://github.com/ryusui-hiro/document-svg/issues/438)).

The model never types a number. Every amount, date and count on a page is a `{{field}}` binding filled from your data, as in [production templates](templates.md), and text that holds a number of its own is sent back. What the model is good at — choosing what goes where — stays with it; what it gets wrong — numbers, text that does not fit, boxes on top of each other — is measured by docsvg.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- A deck file (`schemas/deck-1.0.schema.json`, printed by `docsvg compose deck --schema`): the pages in order, the data fields and the company look.
- The data: a JSON object of field values, or a CSV file with one row.
- The model's answers. docsvg calls no model: an app puts its model behind the `SpecProvider` trait, or calls it itself and checks each answer with `--page` and `--check`. `--answers` replays answers written down earlier, which is how the tests run.
- The fonts the theme names, installed on the machine that runs the checks. Japanese text needs a Japanese font, or every character of it is sent back as one no font draws.
- The repository's made-up example in `tests/fixtures/deck/`: a press line renewal with three options, a cost comparison table, the effect and the approval items, and a fake model whose first answers for two pages are wrong.

## Make a deck {#quick}

<!-- tabs -->
### Command line

```bash
# Every page through the checks, then the deck
docsvg compose deck press-line-renewal.deck.json --data press-line-renewal.data.json \
  --answers press-line-renewal.answers.json --output out

# One page at a time, for an app that calls its model itself
docsvg compose deck deck.json --data data.json --page cost > request.json
docsvg compose deck deck.json --data data.json --page cost --check answer.json --png cost.png
```

### Rust

```rust
use document_svg::deck::{compose_deck_files, DeckOptions};
use document_svg::visual_spec::{ProviderRequest, SpecProvider};

struct MyModel;
impl SpecProvider for MyModel {
    fn propose(&mut self, request: &ProviderRequest) -> Result<String, String> {
        // request.context: page, canvas, theme, fields with their values, rules, a starter page
        // request.diagnostics: what to fix, each with a hint; request.rendered_png: the page drawn
        call_your_model(request)
    }
}

let report = compose_deck_files("deck.json".as_ref(), "data.json".as_ref(),
                                &mut MyModel, "out".as_ref(), &DeckOptions::default())?;
assert!(report.complete);
```
<!-- /tabs -->

The example prints, per page, how many attempts it took (the options page and the cost page each needed two), the files, and what stayed editable in PowerPoint:

```text
  page 2 options          passed after 2 attempt(s)
  page 3 cost             passed after 2 attempt(s)
  deck.pptx PPTX (15908 bytes, 5 page(s), vector)
  editable in PowerPoint: 63 text boxes, 39 shapes, 1 connectors, 0 tables (0 cells), 0 images
```

## The deck file {#deck}

```json
{
  "deck_version": "1.0",
  "id": "press-line-renewal",
  "title": "Press line renewal: request for approval",
  "locale": "en-US",
  "canvas": {"width": 960, "height": 540},
  "theme": {"preset": "light", "colors": {"primary": "#1f4e79", "accent": "#c55a11"}},
  "margin": 32,
  "fields": {
    "b_initial": {"type": "money", "currency": "JPY", "required": true},
    "decision_date": {"type": "date", "format": "MMMM D, YYYY", "required": true}
  },
  "pages": [
    {"id": "purpose", "kind": "purpose", "title": "Why we ask", "notes": "The presses are old and stop often."},
    {"id": "cost", "kind": "cost", "title": "Cost comparison", "examples": ["company/cost-slide.svg"]}
  ]
}
```

| Key | What it holds |
|---|---|
| `fields` | The data's fields as in a [template](templates.md): `text`, `number`, `money`, `date` or `boolean`, with how each is written (currency, decimals, suffix, date pattern, locale) |
| `pages` | In order. `kind` is `purpose`, `current_state`, `proposal`, `cost`, `effect`, `risk` or `approval`; `title` is written by a person; `notes` are the points for the model and are not drawn; `examples` are example pages for the model |
| `theme` | The company look as values only: colours by name, font, sizes |
| `margin`, `align_tolerance` | Room around text and pictures (default 32) and how close two edges may be before they must be equal (default 4; 0 turns it off) |
| `allow_literals` | Text a page may write although it holds digits, such as `ISO 9001` |

`deck_id`, `deck_title`, `page_title`, `page` and `pages` are built-in fields every page can show. Each kind has a short description and a starter page — a title band, the body and a footer with `{{page}} / {{pages}}` — that is given to the model and passes every check on any canvas.

`docsvg compose deck --extract-style slide.svg` reads the colours and fonts a company slide converted with docsvg uses, most used first, with a candidate `theme`. When the slides themselves cannot be sent to a model, send only these values; check them before you use them.

## Numbers come from the data {#numbers}

The check looks at every element's `text` and `alt` and the page's `meta` title and description, outside `{{...}}` and outside `allow_literals`. A number literal is:

- any character Unicode counts as a number: ASCII and full-width digits, Roman numerals (Ⅲ), circled numbers (①), fractions, superscripts and 〇, with the separators between its digits (`1,980`, `3.5`, `2027-04-01`), a currency sign before it and a percent sign after it;
- kanji numerals directly followed by a unit of amount, time or count: 円, 年, か月, 件, 台, 割, 倍 or a percent sign (`一億二千万円`, `三年`).

Kanji numerals in ordinary words (一部, 統一, 万一) are not literals. Headings get no exception: a numbered heading takes its number from `{{page}}`, and a heading that must name a number puts it in the data or in `allow_literals`. When the literal is the value of a field, the hint names the binding to write instead (`{{b_initial}} (¥64,000,000)`).

The report lists every value each page shows, the elements that show it and where it came from (`data`, `default` or `built-in`), and `pages/NN-ID.model.json` keeps the page as the model wrote it, bindings and all.

## What is checked and sent back {#checks}

| Code | Sent back when |
|---|---|
| `literal-number` | Text holds a number, date or amount of its own |
| `undefined-field`, `invalid-binding`, `missing-value` | A binding names no field, is not closed, or names a field the data has no value for |
| `schema` and the [compose codes](compose.md#validate) | The answer is not a visual spec, or names ids or pictures that do not exist |
| `text-overflow`, `text-clipped` | A line drawn with the installed fonts runs out of its box or is cut |
| `missing-glyph` | No installed font draws a character |
| `overlap` | Two boxes partly overlap; one wholly inside another, such as text on a card, is fine |
| `outside-margin` | Text, a picture or a shape with text is closer than `margin` to the edge, or anything is off the canvas; bands and backgrounds without text may reach the edge |
| `misaligned` | Two edges (left and top; right and bottom too between boxes that are not text) are closer than `align_tolerance` but not equal |

Overlaps and edges are measured with the [workspace](workspace.md) queries on the page as drawn. At most 12 overlap and alignment findings go back at once, with the rest counted. When no font is installed at all, a `no-fonts` warning says the drawn text could not be checked and the layout's estimate decides instead.

## The loop {#loop}

Each page goes through the same retry loop as `visual_spec::generate`, at most `--max-attempts` times (default 3). The request carries:

- `instruction`: the page's `notes`, as written;
- `context`: the deck, the page (kind, number, title, what the kind shows), the canvas, theme, margin and tolerance, every field with its binding and its value as it will be drawn, the rules the checks apply, the starter page, the page's examples (an example `.json` must be a valid spec; an `.svg` is given as text, at most 256 KiB);
- on a retry, `previous_output`, `diagnostics` (each with `hint`, what to do) and `rendered_png`, the page drawn, when it could be drawn.

`--page ID` prints the first request; `--check FILE` checks one answer, prints the findings and the next request as JSON, writes the drawing with `--png`, and exits with status 1 when the answer is sent back.

## Files and the report {#report}

| File | What it is |
|---|---|
| `pages/NN-ID.svg`, `.png`, `.sidecar.json` | Each page that passed, as [compose](compose.md) writes it |
| `pages/NN-ID.spec.json`, `.model.json` | The spec as drawn, with the values, and as the model wrote it, with the bindings |
| `deck.pptx` | Every page, rebuilt as shapes, text boxes, groups and connector lines PowerPoint edits; `--pictures` writes each slide as one picture instead |
| `deck.pdf` | Every page as a 96 dpi picture |
| `deck.report.json` | Every attempt and its findings, every value and its source, what the PPTX kept editable (`editable`) and what became a picture (`pictures`, with the slides and the reasons), and `known_limits` |

The deck files are written only when every page passed; the pages that passed and the report always are. Paths in the report are relative and no time is recorded, so the same deck, data and answers give the same files, report included. `known_limits` always says that PowerPoint connectors are not glued to their shapes, that the PDF is pictures, that the theme is not a slide master, what the number check does not find, and that the checks measure the layout, not whether a statement is true.

## Revise a finished deck {#revise}

Composing the deck again after a review changes pages nobody spoke about. `--revise` applies accepted remarks to a finished deck instead: the elements a remark names change, and docsvg shows that nothing else did (issue [#502](https://github.com/ryusui-hiro/document-svg/issues/502)).

```bash
docsvg compose deck deck.json --data data.json \
  --revise requests.json --from out --answers changes.json --output out-2
```

```json
{
  "revision_version": "1.0",
  "deck": "press-line-renewal",
  "requests": [
    {
      "id": "r-cost-note",
      "page": "cost",
      "elements": ["note"],
      "remark": "Say what the comparison means before the amounts.",
      "accepted_by": "Finance lead",
      "source": {"start_seconds": 61, "end_seconds": 68}
    }
  ]
}
```

| Key | What it holds |
|---|---|
| `page`, `elements` | The page's id, and the ids of the elements the remark may change, as in `pages/NN-ID.model.json`. A group stands for everything in it. |
| `remark` | What to change, in words |
| `accepted_by` | Who accepted it. docsvg refuses a request without a name, and does not check the name. |
| `allow_field_changes` | `true` lets a text show other data fields than it shows now. Default `false`. |
| `source` | Optional: where the remark comes from. Given to the model and copied to the record. |

`docsvg compose deck --revision-schema` prints the schema (`schemas/deck-revision-1.0.schema.json`). The model returns changes, not the page:

```json
{"changes": [{"op": "set_text", "id": "note", "text": "The lowest total wins. Over {{period}} that is {{recommended}}: {{b_total}}, against {{a_total}} and {{c_total}}."}]}
```

`op` is `set_text`, `set_style` or `set_placement`. `--answers` holds these lists by page, one per attempt. For an app that calls its model itself, `--page ID` with `--revise` and `--from` prints the request, and `--check FILE` checks one answer.

Every [check of a page](#checks) applies, and these send an answer back too:

| Code | Sent back when |
|---|---|
| `outside-request` | A change names an element no request on the page is about, or adds or removes one, or changes the theme |
| `changed-value` | A text would show other data fields than before, or no longer show one |
| `unanswered-request` | Nothing changes for a request |
| `changed-other` | Another element moves or is drawn differently, such as a neighbour in a grid |
| `covers-other` | An element is moved onto one that is not in the requests |
| `protected-change`, `protection-unverified` | A pixel outside the changed elements differs, or that could not be compared |

`--output` must be a folder without a deck, so the earlier version stays. It receives every file of a deck, and the change record:

| File | What it is |
|---|---|
| `deck.revision.json` | Each request with who accepted it and what changed, before and after; every answer sent back and why; for each page the SHA-256 of both drawings and the pixel comparison |
| `deck.revision.md` | The same for people |

Pages without a request are the earlier files, byte for byte. When a page is refused to the end, the record says so and no deck file is written.

> [!NOTE]
> Before it asks the model, docsvg draws the finished deck again and stops with `base-changed` when a page differs. That happens when the data, the deck file, a picture or the docsvg version changed since. Compose the deck again first.

A remark that needs an element added or removed is not a revision. No real model was run: how often one keeps to the elements it was given is not known.

### From review annotations {#revise-annotations}

The requests can come from [annotations](annotations.md) on a file of the deck, such as the remarks of a [meeting recording](meeting-remarks.md) that a person approved in a [session](sessions.md):

```bash
# Index the reviewed file, then turn what people accepted into requests
docsvg manifest out/deck.pptx --output anchors/v1
docsvg annotate revision-requests notes.json --manifest anchors/v1/manifest.json \
  --deck out --output requests.json

docsvg compose deck deck.json --data data.json \
  --revise requests.json --from out --answers changes.json --output out-2

# Carry over the annotations that were not applied
docsvg manifest out-2/deck.pptx --output anchors/v2
docsvg annotate reanchor notes.json --from anchors/v1/manifest.json \
  --to anchors/v2/manifest.json --revised out-2 --output notes-v2.json
```

An annotation becomes a request when its status is `accepted` or `corrected`, its review says by whom, it has a comment, and its place is on elements of the page. docsvg accepts nothing itself. Read `requests.json` before you apply it: you can narrow `elements` or set `allow_field_changes`. What makes no request is listed:

| Reason | When |
|---|---|
| `not-decided`, `rejected` | No person decided yet, or a person rejected it |
| `no-name`, `no-remark` | The review names nobody, or there is no comment |
| `not-found`, `no-element` | Its place is not on the file, or no element is there |
| `whole-page` | It covers every element of the page: name those to change yourself |

The exit status is 1 when an accepted annotation is left. The names of people are not put in what the model receives. In `deck.pptx` the place is found by the names of the shapes; in `deck.pdf`, and in the SVG or PNG of one page, by the box. The file must be the one docsvg wrote: after PowerPoint saves it again, its hash differs and it is refused.

`--revised` leaves the applied annotations out of the new sidecar; they stay in the old one and in the change record. The others keep their review.

To check statements of the revised deck against a source document, have your model give them as a [grounded answer](grounded-answers.md) and run:

```bash
docsvg annotate verify-answer claims.json --manifest anchors/source/manifest.json
```

docsvg does not make that list of statements itself.

## Structured Outputs and what is not verified {#unverified}

The visual spec schema uses `oneOf`, `allOf` with `if`, `propertyNames`, maps of ids (`placement`, `assets`, theme `colors`) and optional properties, none of which the documented strict subset of Structured Outputs takes. A strict schema would have to turn every map into a list and every optional property into a required nullable one, a second format to keep in step. docsvg therefore asks for the spec without `strict` and validates and retries itself; a test fails when the schema loses those constructs, so the decision is revisited. Not verified against a real model or API:

- whether the API accepts the schema in non-strict mode, or a strict schema derived from it;
- how many image tokens one page PNG costs, and how many drawings are worth sending: the report records each drawing's pixel size and bytes, so log the usage the API returns per attempt and measure;
- how often a model writes numbers despite the rules, and how many attempts a page takes;
- whether sending only the extracted colours and fonts, instead of the company's slides, keeps the look close enough.

## Pitfalls {#pitfalls}

> [!WARNING]
> The checks measure; they do not judge. A page that passes can still say the wrong thing or show the right number under the wrong heading. Read the pages and the `values` of the report before you submit them.

> [!WARNING]
> PowerPoint connectors are not glued to the shapes they join, and labels are separate text boxes. Moving a box in PowerPoint leaves its arrow behind; change the page's spec and compose again instead.

> [!WARNING]
> Text is checked with this machine's fonts. Run the checks where the deck's fonts are installed, or a page that passes here can overflow there.

> [!WARNING]
> A number spelled out in words (`twelve`, `十二`) is not found. Keep the rules in the request and read the `model.json` of each page.

## Related pages {#related}

- [Diagrams from a visual spec](compose.md): the spec each page is, and what each format keeps.
- [Production templates from data](templates.md): fields, typed values and bindings.
- [Visual workspace for reasoning](workspace.md): the geometry queries behind the overlap and alignment checks.
- [SVG for AI prompts](ai.md): few-shot examples and checking what a model wrote.
- [The docsvg tools from the OpenAI Responses API](responses-api.md): running docsvg's tools from an app that calls the API.
