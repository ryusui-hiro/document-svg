# Work card drafts from a demonstration

`docsvg demonstration` takes the steps a model saw in a recording of a person showing a task, checks each one against your documents and your floor plan, and drafts a [work card](work-cards.md) and [action sketches](action-sketches.md) from them.

Showing a task is often quicker than writing its card. A model can say when each step starts and ends, what is handled and where. What it cannot do is decide that the step is allowed. So a person first lists the objects, places and limits; every quote the model gives is looked up in the document; and whatever could not be checked waits behind a safety hold. docsvg calls no model, sends nothing and commands no robot, and nothing is learned from how the person moved.

## Before you begin {#before}

- The documents of the task, such as the as-built drawing and the work standard, in a format docsvg converts.
- The frames the model watched. Take them out of the video with another tool and put `frames.json` beside them. A folder [`docsvg robotlog read`](robotlog.md) wrote works too.
- To check keepout areas: a [map of the cell](spatial.md) and the camera's plane calibration, the file `docsvg sketch resolve --planar` reads. Both have to be in the same frame.

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 1.5, "file": "f03.png"}]}
```

## Say what may be named {#setup}

```json
{"schema": "document-svg/demonstration-setup", "schema_version": "1.0",
 "card_id": "tray-demo", "title": "Kit parts into tray T-1", "camera_id": "top-camera",
 "documents": [{"role": "drawing", "document_id": "DWG-T1"},
               {"role": "procedure", "document_id": "WS-12"}],
 "objects": [{"id": "P-101", "label": "Bracket", "kind": "part",
   "properties": {"mass": {"value": 120, "unit": "g",
     "source": {"document": "drawing", "quote": "P-101 mass 120 g"}}}}],
 "locations": [{"id": "T-1/A", "label": "Slot A",
   "source": {"document": "drawing", "quote": "Slot A"}}],
 "limits": [{"id": "max-payload", "parameter": "mass", "op": "at_most",
   "value": 0.5, "unit": "kg", "actions": ["pick", "place", "move"],
   "source": {"document": "procedure", "quote": "Max payload 0.5 kg"}}]}
```

An object, a place or a limit can say where a document mentions it. The quote is looked up, and the number has to be in it; if either is missing the command stops with exit status 3. Give `page` when the document has several pages. A limit is compared with the property of the object, with a parameter the step gives, or with `duration`, the step's seconds in the recording. Limits come only from this file, never from the model.

```bash
docsvg demonstration context tray.setup.json --read frames \
  --doc drawing=tray.svg --doc procedure=ws12.pdf --output context.json
```

`context.json` holds the instructions, what can be named, the seconds of the frames and an `answer_schema` that takes nothing else. Give the model this file, the frames and the documents. A step of its answer looks like this:

```json
{"id": "place-1", "text": "Puts the bracket into slot A.",
 "start_seconds": 2.0, "end_seconds": 3.0,
 "action": "place", "object": "P-101", "destination": "T-1/A", "parameters": [],
 "grounds": [{"text": "The robot may lift this much.", "document": "procedure",
   "quote": "Max payload 0.5 kg", "page": 1, "values": [{"value": 0.5, "unit": "kg"}]}],
 "sketch": {"frame_seconds": 2.5, "object_box": [0.1, 0.4, 0.2, 0.5],
   "destination_box": [0.4, 0.4, 0.5, 0.5], "arrow": {"from": [0.15, 0.45], "to": [0.45, 0.45]}},
 "confidence": null}
```

Coordinates are fractions of the frame's width and height. When what the person does is no action of a work card, `action` is null and the words are kept.

## Make the draft {#draft}

```bash
docsvg demonstration draft tray.setup.json --steps answer.json --read frames \
  --doc drawing=tray.svg --doc procedure=ws12.pdf \
  --planar plane.json --map maps/cell --clearance 0.05 --output draft
```

```text
drafted pick-1 (1-2 s, pick)
unconfirmed place-1 (2-3 s, place)
  number_mismatch: …
rejected place-2 (4-5 s, place)
  keepout: its sketch reaches the keepout area press
draft card: draft/card.json
1 drafted, 1 unconfirmed, 0 unmapped, 1 rejected. Nobody has reviewed this; the card does not run until a person approves it.
```

| Status | Meaning |
|---|---|
| `drafted` | Its quotes and numbers were found, no limit is broken and its sketch reaches no keepout area. Still a proposal |
| `unconfirmed` | Something could not be checked: a quote that is not there, a number that differs, no frame of those seconds, a sketch off the calibrated plane. The step is on the card behind the hold `confirm-STEP` |
| `unmapped` | No action of a work card, or an object or place the setup does not list. Left out for a person |
| `rejected` | It breaks a limit, or its sketch reaches a keepout area. Left out, with the reason; its sketch is marked rejected |

Every step after one that was left out waits behind `gap-STEP`: without the missing step it may make no sense. Without `--planar` and `--map` no place is checked, and every step that picks, places or moves waits behind `keepout-not-checked`.

The exit status is 0 when every step was drafted, 1 when one was not, and 3 when the setup or the answer is refused, for example because it is about another setup or recording.

## Review it {#review}

| File | What it holds |
|---|---|
| `card.json`, `card.spec.json` | The draft card, and the spec it can be generated from again with the sidecars below |
| `sketches/STEP.json`, `.svg`, `.png` | The sketch as a model's proposal, drawn on its frame, and the frame |
| `annotations/ROLE.json` | Per document, the quotes found and the place of each step, with its seconds of the recording, waiting for [review](annotations.md) |
| `report.json`, `report.md` | What became of every step and why |

`docsvg workcard run` refuses the card until a person approves this content, and a held step does not run until its hold is released:

```bash
docsvg workcard review draft/card.json submit --by alice
docsvg workcard review draft/card.json approve --by bob --doc drawing=tray.svg --doc procedure=ws12.pdf
docsvg workcard sign-off draft/card.json --role operator --by carol --hold confirm-place-1
```

Correct the card by hand where the model was wrong. A sketch is edited with [`docsvg sketch import`](action-sketches.md).

## From Rust {#api}

```rust
use document_svg::demonstration::{Ground, Setting, draft};

let ground = Ground::open(calibration, map_folder, 0.05)?;
let made = draft(&Setting { setup: &setup, recording: &recording, ground: Some(&ground), /* … */ }, &answer)?;
for step in &made.report.steps {
    println!("{}: {}", step.id, step.status.name());
}
```

There is no MCP tool. The schemas are `schemas/demonstration-*-1.0.schema.json`.

## Not verified {#unverified}

This was tested with a synthetic demonstration and made-up answers. No real recording, model, camera or robot was used.

- Whether the steps a model finds are as fine as the steps of a work card.
- Whether a person's movements fit the six actions. What does not fit is left to a person.
- How close the boxes a model draws are to the objects.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Drafted does not mean correct.** It means the quote is in the document and nothing broke a listed limit. Whether the step is what the person did, or a good idea, is for the reviewer.

> [!WARNING]
> **A sketch is taken as lying flat on the calibrated plane.** What stands above it is seen further from the camera than it is. Use `--clearance`, and do not take `clear` for a collision check.

> [!WARNING]
> **Only listed limits are checked.** A limit of the work standard that the setup leaves out is not noticed.

> [!WARNING]
> **A recording shows people.** Faces and workplaces are in the frames and in `sketches/`. Decide before you send them to a model or share the draft.

## Related pages {#related}

- [Robot work cards](work-cards.md): approving, signing off and running the card.
- [Action sketches](action-sketches.md): the sketches and the calibration.
- [Grounded answers](grounded-answers.md): how a quote and its numbers are looked up.
- [Failure hypotheses](failure-hypotheses.md): when the robot's own run then fails.
