# Robot work cards

A robot work card is a task for a robot — observe, pick, place, inspect — in which every step keeps the place in an as-built drawing or procedure it rests on, and `docsvg workcard` checks that those places still say the same thing before the card may run.

Use it when a cell works from drawings and work standards that get revised: a tray layout that says which part goes in which slot, a work standard with a payload limit and a safety hold. A card records each piece of evidence with the document id, the source SHA-256, the display revision, the page, SDK selectors and annotation ids, the quoted text and the typed value with its unit. When a document is revised the card becomes stale and is blocked; it is never re-pointed to the new revision. Nothing in docsvg moves a robot: execution stops at an adapter boundary, and the only adapter included is a fake that reads fixed observations.

## Before you begin {#before}

- A `docsvg` newer than 2.3.0 is on your `PATH`. See [Installation](installation.md#cli).
- Documents docsvg converts, with the [anchors and annotations](annotations.md) they get, and an [inspection recipe](inspection-recipes.md) that reads the values the card needs.
- A card spec: the card with `{evidence-id}` placeholders and where each piece of evidence is found. `tests/fixtures/workcard` holds a complete one (`tray-kitting.spec.json`) with a self-made tray drawing in four revisions, a work standard PDF, its annotation sidecar and a fake adapter script, all written by `scripts/generate-workcard-fixtures.py`.

## Make and check a card {#run}

```bash
docsvg workcard generate tray.spec.json --recipe tray.recipe.json \
  --doc drawing=tray.svg --doc procedure=ws12.pdf \
  --annotations procedure=ws12.annotations.json --output card.json
docsvg workcard validate card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --adapter fake.json
docsvg workcard review card.json submit --by alice
docsvg workcard review card.json approve --by bob --doc drawing=tray.svg --doc procedure=ws12.pdf
docsvg workcard sign-off card.json --role operator --by carol
docsvg workcard render card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --output card/
```

```text
tray-kitting-t1 revision 1: current, 10 of 10 evidence resolved, executable: false
  the card is draft and not approved for this content
tray-kitting-t1 revision 1: in_review (sha256:05ba7c99…)
tray-kitting-t1 revision 1: approved (sha256:05ba7c99…)
tray-lock released by operator
tray-kitting-t1: 15 file(s) in card; 10 evidence crop(s), 0 not drawn
```

1. **Generate** plans the recipe once on the documents and takes each piece of evidence from a recipe step or an annotation. A value read from the documents replaces its placeholder (`T-1/{p101-slot}` becomes `T-1/A`) and fills the step parameters that name it. A missing or ambiguous target generates nothing and says which.
2. **Validate** checks the card on its own (undefined or duplicate objects, conflicting goals, dependency cycles, parameters that disagree with their evidence, undeclared capabilities) and, with `--doc`, resolves every piece of evidence on the documents as they are now.
3. **Review** binds approval to the card's content digest. Approving needs the card in review and a validation of the same content that is `current`; any later change to the content undoes it.
4. **Sign-off** releases the safety holds of one role on approved content.
5. **Render** draws a printable A4 card (SVG and PDF) from the JSON with a crop of each piece of evidence outlined on its page, and writes a bundle with hashes.

Exit status 0 means generated, current, approved, rendered or completed; 1 means blocked, invalid, stale, broken, refused or not completed; 2 means a file could not be read.

## The card {#card}

A card (`schemas/1.0/work-card.schema.json`) has a `cardId` and `revision`, the task and its recipe, the documents at the revisions read, the evidence, objects, locations, preconditions, safety holds, steps, the capabilities they need, the review state and sign-offs. Unknown keys are refused, so a hold or a precondition is never dropped by a reader that does not know it.

- **Evidence** is read from a document (`basis: document`) or inferred (`basis: inferred`, reported as a warning). Selectors are in order of preference: an element id, which belongs to one rendition, then a text quote with its prefix and suffix, which does not.
- **Steps** have an action (`observe`, `pick`, `place`, `move`, `inspect`, `wait`), an object and a destination, typed parameters with their evidence, the steps that must be completed first (`after`), preconditions, holds and expected results. Order comes from `after`, never from the position in the list.
- **Checks** are `object_at`, `locations_empty`, `quantity` and `hold_released`. Page coordinates are never robot poses: a pose carries its own frame, unit and calibration revision.

## Revisions and stale cards {#revisions}

```bash
docsvg workcard validate card.json --doc drawing=tray-rev-c.svg --doc procedure=ws12.pdf --recipe tray.recipe.json
```

```text
evidence p102-slot: stale; on the current revision it is resolved by recipe and reads C
evidence p103-slot: stale; on the current revision it is resolved by recipe and reads B
tray-kitting-t1 revision 1: stale, 3 of 10 evidence resolved, executable: false
  a document changed since the card was made; the card is blocked and its evidence is not re-pointed
```

On the revision the card was made on, each piece of evidence is `resolved`, `orphaned`, `ambiguous` or `changed` (the text there is no longer the quote). On another revision of the same document it is `stale`; with `--recipe` the recipe is planned again to say where it would be now and whether the value changed, and without it the quote is looked for. The card is not changed either way: generate a new revision of it and review that.

## Runs and adapters {#runs}

```bash
docsvg workcard evaluate card.json --observation seen.json --calibration cal-2026-12-01
docsvg workcard run card.json --adapter fake.json --doc drawing=tray.svg --doc procedure=ws12.pdf --max-steps 3 --output run.json
docsvg workcard run card.json --adapter fake.json --doc drawing=tray.svg --doc procedure=ws12.pdf --resume run.json --output run.json
```

- **Evaluate** decides the preconditions and expected results on one observation, the same way every time. An observation under another calibration, a part not seen or seen twice is `unconfirmed`, never `satisfied`.
- **Run** refuses a card that is not current, not approved for its content, or needs a capability the adapter does not offer. Each step gets an operation id derived from the run, the card digest and the step, so a resend or a resume sends the same id and a completed step is never sent again. A step completes only when the observation after it satisfies its expected results; an adapter that says `success` while the part is somewhere else fails the step. A step behind an unreleased hold is `held` and not sent.
- **The adapter boundary** is the `RobotAdapter` trait (`capabilities`, `observe`, `execute`). Grasp poses, motion planning, contact and joint limits stay the adapter's; docsvg never sends coordinates read from a page.

## From code and agents {#api}

```rust
use document_svg::workcard::{self, ValidateOptions};
let report = workcard::generate(&spec, Some(&recipe), &documents);
let validation = workcard::validate(&card, &ValidateOptions { documents: &current, recipe: None, adapter: Some(&capabilities) });
```

- **Rust:** `document_svg::workcard::{generate, validate, validate_value, review, sign_off, evaluate, run, render_card, export_bundle, load_bundle, card_from_svg}`, the `RobotAdapter` trait and `FakeAdapter`.
- **MCP:** `validate_work_card` checks a card, and with documents its evidence, without writing anything or sending anything to a robot.
- **Node.js, Python and WebAssembly:** not offered; run `docsvg workcard`.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Nothing here was run on a robot.** No robot, simulator, ROS stack or vision-language-action model was driven or tested. The fake adapter proves the contract — operation ids, resumes, holds, completion from observations — not that any motion is safe.

> [!WARNING]
> **Generate and validate with the same convert options.** Element ids belong to one rendition. Another docsvg version or option gives another `renditionId`, and the card is stale on it — even with the same source — until it is generated again; its crops are not drawn either.

> [!WARNING]
> **Approval is of the content, not the file.** Changing a step, a hold or a value undoes the approval and every sign-off. The review state lives in the card, bound to its digest; it is not an [annotation session](sessions.md).

> [!WARNING]
> **The card validates its evidence, not the task.** A current card says the documents still say what it quotes; whether the slot or the payload limit is right is for the person who approves it.

## Related pages {#related}

- [Inspection recipes](inspection-recipes.md): The recipes that read a card's values.
- [Work card drafts from a demonstration](demonstrations.md): a card or sketch drafted from a recording of a person showing the task.
- [Anchors and annotations](annotations.md): The selectors and sidecars a card's evidence uses.
- [Templates](templates.md): The template engine the printable card is drawn with.
- [Command line](cli.md): Every `docsvg` subcommand.
