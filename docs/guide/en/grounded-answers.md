# Grounded answers

`docsvg annotate verify-answer` checks a language model's answer about a document claim by claim, without any model (issue [#440](https://github.com/ryusui-hiro/document-svg/issues/440)). The model returns its answer as claims, each naming the place in the document it rests on: the page, the words quoted, the element ids, a box. docsvg looks every place up on the revision you have and drops the evidence that is not there, with the reason.

The model proposes and docsvg verifies. The check is string and number comparison only: `supported` means the cited text exists where the citation says, in this revision, and holds the claim's numbers; it does not mean the claim is true, complete or a correct reading. "The document does not say" is a valid answer and is reported as `abstained`, not as a failure.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- The document as docsvg reads it: a folder written by `docsvg manifest --output` (manifest and element indexes, see [Anchors and annotations](annotations.md)), or the file itself.
- An answer in the shape of [`schemas/1.0/grounded-answer.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/1.0/grounded-answer.schema.json). For Structured Outputs in strict mode, use `grounded-answer.strict.schema.json`: every field required, optional ones `null`, no selector union. `docsvg annotate answer-schema [--strict | --report]` prints them.
- The repository's self-made fixtures in `tests/fixtures/grounding/`: a made-up quotation with its specification in two revisions, an English data sheet, and hand-written fake answers with correct, misquoted, invented, wrong-page, stale, ambiguous, renumbered, wrong-unit, uncited, inferred and computed claims. No model wrote them.

## Check an answer {#quick}

<!-- tabs -->
### Command line

```bash
# Index the document once; the answer names its document id
docsvg manifest estimate-v1.md --document-id fixture-estimate --output anchors/estimate

# Check every claim; keep the claims that passed and draw their evidence
docsvg annotate verify-answer answer.json --manifest anchors/estimate/manifest.json \
  --kept kept.json --annotations evidence.json
docsvg annotate overlay evidence.json --manifest anchors/estimate/manifest.json \
  --page page-0001 --output evidence.svg --compose

# Or index in memory, and print the report as JSON
docsvg annotate verify-answer answer.json --input estimate-v1.md --json
```

### Rust

```rust
use document_svg::sdk::{self, grounding, IndexOptions};

let document = sdk::index_path("estimate-v1.md".as_ref(), &Default::default(), IndexOptions {
    document_id: Some("fixture-estimate".into()),
    ..IndexOptions::default()
})?;
let answer: grounding::GroundedAnswer =
    serde_json::from_slice(&std::fs::read("answer.json")?)?;
let report = grounding::verify(&answer, &document.manifest, &document.indexes());
for claim in &report.claims {
    println!("{} {}", claim.id, claim.status.name());
}
let kept = grounding::kept_answer(&answer, &report);
```

### MCP

```json
{"name": "verify_answer",
 "arguments": {"answer_path": "answer.json", "input": "estimate-v1.md", "kept": true}}
```
<!-- /tabs -->

On the fixture answer `tests/fixtures/grounding/answers/estimate-mixed.json` it prints one block per claim and ends with:

```text
wrapped-line supported (1 of 1 citation(s) found)
  citations[0] on page-0001 (matched at level nfkc): "本見積の有\n効期限は発行日から３０日間です"
wrong-page wrong_page (0 of 1 citation(s) found)
  wrong_page at citations[0]: the quote is not on page-0001 but on page-0002
number-changed number_mismatch (1 of 1 citation(s) found)
  citations[0] on page-0001: "1,200 円"
  number_mismatch at values[0]: 12000 is not in the cited text
unsupported: 9 of 26 claim(s) supported, 1 inferred only, 16 not; 19 of 30 citation(s) found on fixture-estimate (2 page(s), 2 index(es)), 11 dropped
Supported means the cited text exists where cited; it does not mean the claim is true.
```

The exit status is 0 when every claim is supported or inferred with its citations found, or the answer abstained; 1 otherwise or when the answer is malformed; 2 when a file could not be read.

## The answer {#answer}

| Field | What it holds |
| --- | --- |
| `document` | `documentId` (the manifest's) and `revision` (its `sourceSha256`, the revision the model read) |
| `answerStatus` | `answered`, or `not_in_document` with no claims |
| `claims[]` | `id`, `text`, `kind`, `citations`, `values`, `computation` |
| `kind` | `quoted` (says what the cited text says), `computed` (a number from quoted numbers by a formula; `computation` required), `inferred` (the model's own conclusion) |
| `citations[]` | `pageId` (`page-0001`) or `page` (the physical number from 1), and `quote` (`exact`, `prefix`, `suffix`), `elementIds`, `bbox` (page points) or SDK `selectors`; `documentId` and `revision` default to the answer's |
| `values[]` | the numbers the claim states, each with its `unit` |
| `computation` | `formula` (input names, numbers, `+ - * /`, brackets), `inputs` (name, value, unit, citation) and `result` (value, unit, `decimals`) |

`page` is the physical page number from 1, as `docsvg prompt` and `read_pages` number pages, not a number printed on the page.

## What is checked {#checks}

Each citation, in this order:

| Status | When |
| --- | --- |
| `wrong_document` | it names another document id |
| `stale_revision` | its revision (or the answer's) is not the document's `sourceSha256` |
| `invalid` | no page, a page id and number that disagree, nothing to look for, an empty quote |
| `page_not_found` | the document has no such page |
| `element_not_found` | a cited element is not on the page |
| `quote_not_found` | the quote is on no page of the document |
| `wrong_page` | the quote is not on the cited page but on another; `foundOn` says where. The citation is not moved |
| `location_mismatch` | the quote is on the page, but not in the cited elements, box or selectors |
| `ambiguous` | the quote occurs more than once and the prefix, suffix, elements or box do not tell which; `candidates` lists them |
| `found` | found once, where cited |

Then each claim: `supported` when all of its citations were found and its numbers are in them; otherwise the first problem in the order above, or `uncited` (a quoted claim, or a computation input, without a citation), `number_mismatch` (a number in `values` or in the claim's text is not in the cited text), `unit_mismatch` (the number is there with another unit) or `computation_mismatch` (the formula does not give the result). An `inferred` claim is at best `inferred_only`. A claim with one found and one invented citation is not supported: the found one stays in `evidence`, the other goes to `dropped`.

Three kinds of evidence hold the words but not a current number ([#503](https://github.com/ryusui-hiro/document-svg/issues/503)), and each has its own status:

- `struck_value`: the number is in the cited text only where it is drawn struck through, as a corrected document crosses out the old amount. The element index marks struck text (`struck`, see [Anchors and annotations](annotations.md)): `line-through` where the source styles the text so (Word, PowerPoint, Excel, HTML, Markdown), and `stroke` where a separate thin line crosses it at mid height, as a PDF draws a strike, judged by the same rule as `docsvg prompt` (between 0.1 and 0.5 em above the baseline, at most a quarter em thick, ending within an em of the text), so underlines and table rules are left alone. A `stroke` strike is an estimate from the drawing. Quoting the old and the new amount together does not make the old one current.
- `symbol_not_number`: the cited text is a mark that tables write in place of a number: dashes (`-`, `―`, `ー`), `X` or `×`, `*`, dots or an ellipsis, `?`, `#`, `/`, or `n.a.`, `n/a`, `nd`, `nil`, `NaN`. A withheld `X` is not 0.
- `blank_cell`: the cited elements or box hold no text, such as an empty table cell; `blank` is set on the citation.

What a symbol means is the document's legend's to say, not docsvg's. Give it with `--legend` (a JSON object, the key `""` for a blank cell) and the reason carries it as `meaning`:

```bash
echo '{"X": "withheld", "-": "none", "": "not surveyed"}' > legend.json
docsvg annotate verify-answer answer.json --manifest anchors/stats/manifest.json --legend legend.json
```

In Rust, `grounding::verify_with` takes a `VerifyOptions` with the legend.

## How quotes are compared {#normalization}

A quote is looked for at four levels and the first that finds it is reported as `matchLevel`, with the document's own words in `documentText`. The quote in the answer is never rewritten.

| Level | Rule |
| --- | --- |
| `exact` | code point for code point |
| `whitespace` | whitespace next to a CJK character (Han, kana, CJK punctuation, full-width forms) is removed, because Japanese and Chinese break lines without a space; any other run of whitespace, line breaks included, is one space |
| `nfkc` | invisible format characters (U+00AD, U+200B, U+200C, U+200D, U+2060, U+FEFF) are removed and the text is put in Unicode NFKC: `４５` is `45`, `ﬁ` is `fi`, `℃` is `°C` |
| `hyphenation` | a hyphen after a letter at the end of a line, before a lower-case letter, is removed with the line break: `speci-` / `fication` is `specification` |

At every level a match may not cut a number: `48,000 円` is not found inside `3,448,000 円`. Case, other dashes, quotation marks and digit grouping are never equated. Numbers are read after the `hyphenation` level: digits with optional thousands commas and a decimal part; digits inside identifiers such as `A-1`, `IP54` or `Q-2026-0042` are not numbers. A unit belongs to a number when it follows it (past spaces) and does not go on with a letter (`kW` is not `W`), or precedes it for a currency sign.

For percentages only, a single comma with one or two fractional digits and no spaces within the number is read as a decimal: cite `0,25 %` exactly and supply `value: 0.25`, `unit: "%"`. Three-digit grouping still applies (`1,250 %` means 1250 %). This is a notation rule, not locale detection; keep separate values in separate cells or use a space after a list comma.

A PDF can draw one number in pieces for kerning, so the index holds `2,`, `0` and `5` as three elements with line breaks between them. Where the element index marks the pieces as one string (`continuesPreviousText`: the same `TJ` operator, drawn end to end on one baseline), the number is read whole: cite the text as indexed (`2,\n0\n5\n \n%`) and supply `value: 2.05`. A citation that takes only some of the pieces does not support the number they would spell alone (`5 %`). The quote, its range and its elements stay as they are; pieces of separate operators, table columns and words a space apart are never joined, and nothing is joined for other formats.

## Prompting the model {#prompting}

Give the model the pages as text with their ids and positions, ask for the schema, and make "not in the document" an allowed answer:

```bash
docsvg prompt estimate-v1.md --mode outline --format json > pages.json
docsvg annotate answer-schema --strict > grounded-answer.strict.schema.json
```

```text
Answer only from the pages below. Return JSON that matches the schema.
Split the answer into claims. For every claim, cite the page number as given,
copy the exact words from the page text into quote.exact, and add the element
id when the words are in a table cell. Use kind "computed" with the formula and
a citation for every input when you calculate, and "inferred" when the pages do
not say it directly. If the pages do not answer the question, return
answerStatus "not_in_document" and no claims. Do not state a number shown
struck through (~~like this~~), and do not read a symbol such as X, - or …,
or a blank cell, as a number.
```

[SVG for AI prompts](ai.md) has the same prompt beside the other tools.

## Pitfalls {#pitfalls}

> [!WARNING]
> `supported` is not "true". It says that the cited words exist at the cited place in this revision and contain the claim's numbers. A claim can quote the right sentence and still misread it; meaning and facts outside the document are not checked.

> [!WARNING]
> A revision mismatch is reported, not repaired. An answer made on an older revision is `stale_revision` even where the words survived; check the new revision with a new answer, or leave `revision` out to look the quotes up on the current text.

> [!WARNING]
> A PDF may draw one word as several text elements, and the element index puts a line break between them. The `whitespace` level reads that break as a space, so `Valve` is not found where the page draws `Val` and `ve`; quote the indexed text, or cite the element ids (see [When a word spans text elements](annotations.md#split-quote)).

> [!WARNING]
> Boxes are compared with text boxes estimated from font sizes, within 2 points. Use element ids for table cells and lines; use a box only to tell repeated words apart.

> [!WARNING]
> A citation without a quote rests only on the elements it names. Cited elements that are not next to each other stay separate runs: the text between them is not evidence, and a number in one element and a unit in another do not make `12 mm`. Cite every element the value is in.

> [!WARNING]
> Whether a given model accepts the strict schema in strict mode, and how its quotes vary in practice, has not been verified here: no model was run. The fixtures are hand-written fakes.

## Related pages {#related}

- [Anchors and annotations](annotations.md): the manifest, element ids, selectors and overlays the verifier uses.
- [SVG for AI prompts](ai.md): `docsvg prompt`, `read_pages` and the read-only `verify_answer` tool.
- [Robot work cards](work-cards.md): evidence with typed values checked on documents.
- [Features at a glance](capabilities.md): the `grounded_answer` operation in each runtime.
