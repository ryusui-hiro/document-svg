# Action sketches for robot policies

`docsvg sketch` keeps the boxes, points and arrows a person or a vision-language-action model draws on a camera frame as a typed, versioned contract (RFC [#325](https://github.com/ryusui-hiro/document-svg/issues/325)): checked, drawn as an editable SVG overlay, read back from a hand-edited SVG as a patch, carried between image pixels, the view and a document page without mixing them, and encoded for a policy that reads sketches, such as Action-Sketcher.

A sketch is a plan on one fixed observation, not a robot command. It keeps the observation's id and SHA-256, the display and viewport revisions, a plan revision, who or what drew each part and whether a person confirmed it. Physical coordinates come only from a calibration you supply, and every place says whether it was resolved, is ambiguous, lacks depth or rests on an old calibration. No model is run and nothing reaches a robot: policies here are recorded responses and a fake adapter.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- A sketch: the JSON Schema is [`schemas/robot-sketch-0.1.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/robot-sketch-0.1.schema.json), also printed by `docsvg sketch schema`. It describes sketches, patches, recordings, policy profiles, recorded policy responses, calibrations and receipts. Version 0.1 is a proposal and may change.
- The repository's self-made fixtures in `tests/fixtures/action-sketch/` (a cup to be placed, a tray to be wiped from above, failure cases and two recordings), written by `scripts/generate-action-sketch-fixtures.py`. No camera picture, model output or dataset sample is in them.

## Check, draw, edit, replay {#quick}

<!-- tabs -->
### Command line

```bash
# Check a sketch, and what the demo Action-Sketcher profile accepts
docsvg sketch validate place-cup.sketch.json --profile

# The editing overlay (with the sketch in its metadata), the policy picture and a manifest
docsvg sketch render place-cup.sketch.json --background frame.png --output out

# Read a hand-edited overlay back: a typed patch and the sketch after it
docsvg sketch import out/overlay.svg --output edited.json --patch-output edit.json

# Apply a patch made on the current revision; another revision is a conflict
docsvg sketch patch place-cup.sketch.json edit.json --output next.json

# What the policy would be given, and what a recorded response means
docsvg sketch encode place-cup.sketch.json
docsvg sketch decode place-cup.sketch.json response.json --output proposed.json

# Replay a recording and check each event's expected outcome
docsvg sketch replay place-cup.recording.json
```

### Rust

```rust
use document_svg::action_sketch::{self, ValidateOptions};

let text = std::fs::read_to_string("place-cup.sketch.json")?;
let (sketch, report) = action_sketch::validate_text(&text, &ValidateOptions::default());
for issue in &report.issues {
    println!("{} {} {:?}", issue.code, issue.path, issue.primitive_id);
}
if let Some(sketch) = sketch {
    let overlay = action_sketch::render(&sketch, &Default::default())?;
    std::fs::write("overlay.svg", overlay.svg)?;
}
```
<!-- /tabs -->

`replay` on `tests/fixtures/action-sketch/place-cup.recording.json` prints one line per event and ends with:

```text
 36 check-receipt    superseded plan_revised newer_observation
 37 policy-request   conflict
 ...
 42 check-receipt    stale calibration_changed newer_observation freshness_expired
place-cup-01: 42 events, 0 mismatches (profile action-sketcher-libero-demo@0.1-demo, clock recording-01)
```

`validate`, `patch`, `resolve`, `decode` and `replay` exit with 1 when the sketch is invalid, the patch is rejected, a place is not resolved, the response is rejected or an event did not match; 2 when a file could not be read.

## The sketch {#sketch}

| Part | What it holds |
|---|---|
| `sessionId`, `taskId`, `stepId`, `sketchId`, `planRevision` | Which plan this is; every accepted edit makes a new revision with `provenance.parentRevision` |
| `referenceObservationId`, `observation` | The fixed frame the plan rests on: id, camera, capture time and clock domain (`synced`, `unsynced`, `unknown`), sequence, size, calibration id and revision |
| `source` | The bytes sketched on by `contentHash`; a file name is for people and never identifies the source |
| `display` | `displayAssetRevision` (what is shown and where), `viewportRevision` (zoom, pan, device pixel ratio only), `imageToView` and the `steps` it was made from: `crop`, `resize`, `letterbox`, `rotate`, `mirror` |
| `space` | `image-pixel` (px), `page-pt` (pt) or `drawing-unit`, origin top-left. A physical frame is never a sketch space |
| `primitives` | `box` (`xyxy`), `point` (`xy`), `translation-arrow` (`fromPointId`/`toPointId` or `from`/`to`), `path` (`points`), `rotation-cue` (centre, `axis`, `axisFrame`, `direction`), each with a stable `id`, `label`, `objectTrackId` and origin |
| `relations` | `part-of`, `move-to`, `avoid`, `inspect`: a meaning layer, never read from the shapes |
| `intent` | `operation`, `targetRef`, `destinationRef`, `resolution` (`image-only` or `frame-resolved`), an instruction shown and passed on, never a command |
| `provenance`, `review` | `human-drawn`, `human-edit`, `model-proposed`, `imported-svg`, `recorded` or `simulator`; `proposed`, `confirmed` or `rejected`, a confirmation counting only for its `planRevision` and `contentHash` |

The content hash leaves out `review` and the viewport, so zooming does not change what a person confirmed or what a receipt rests on.

## Validation {#validation}

Each issue has a code, a JSON path and the primitive it concerns. Errors make the sketch invalid; warnings do not.

| Code | Meaning |
|---|---|
| `non_finite_number`, `invalid_json`, `unknown_field`, `missing_field` | NaN or Infinity, broken JSON, a field the version does not have, a required field missing |
| `unknown_primitive`, `unknown_relation` | A kind this version does not know; never drawn or guessed |
| `inverted_box`, `degenerate_arrow`, `out_of_bounds`, `missing_frame` | Corners in the wrong order, an arrow with no length, a coordinate off the image, a rotation cue without its axis frame |
| `dangling_reference`, `reference_kind_mismatch`, `duplicate_id`, `duplicate_track` | A reference to nothing or to the wrong kind, a reused id or object track |
| `point_outside_parent` | A point `part-of` a box lies outside it. A goal with no such relation may lie anywhere |
| `observation_mismatch`, `invalid_hash`, `space_source_mismatch`, `unit_mismatch`, `transform_mismatch` | The plan names another frame, a hash is not `sha256:`, the space does not fit the source, the unit is not the space's, `imageToView` is not what its steps make |
| `unsupported_primitive`, `unsupported_relation`, `unsupported_intent` | With a profile: what that policy does not accept |
| `stale_confirmation`, `track_unresolved`, `clock_unsynced` (warnings) | A confirmation of another revision, an object track not resolved, a clock not synchronised |

## Overlay and hand edits {#overlay}

`render` writes `overlay.svg`, `policy-raster.svg` (`--png` adds a PNG), `sketch.json` and `manifest.json`. The overlay keeps each primitive in its canonical coordinates inside a group whose transform is `imageToView`, with `data-sketch-id` and `data-sketch-kind`, and the whole sketch in `<metadata id="docsvg-robot-sketch">`. A background is embedded only when its SHA-256 is the sketch's source.

`import` reads an overlay back, transforms and all: shapes moved, resized, added or deleted in an SVG editor become `set-geometry`, `add` and `delete` operations of a patch on the revision in the metadata. An arrow drawn between two points follows them; deleting a point deletes what refers to it. An SVG without the metadata needs `--base`.

The policy picture is drawn apart from the overlay, in the profile's own size, colours and line widths; its manifest says what was drawn, what was not and that the drawing style was not verified against the policy's training data.

## Coordinates {#coordinates}

`project --to view|device|page` returns every primitive's canonical coordinates beside the projected ones, with the matrix used. Page coordinates need the page id and the rectangle the image fills (`--page-id`, `--page-rect`); nothing is placed on a page by default. View, device and page coordinates are never written back into the sketch.

`resolve` takes a calibration and returns each place in its frame with a status:

| Adapter | Resolves | Says |
|---|---|---|
| `--planar` | A homography from the image to a plane in metres | Points on the plane `resolved`; a box `ambiguous` (an object, not a place on the plane); outside the valid region `ambiguous` |
| `--pinhole` | Intrinsics, a camera-to-frame matrix and depth samples of the same observation | `missing-depth` without a sample nearby; lens distortion `unsupported` |
| `--spatial` | A `spatial.json` from [`docsvg spatial map`](spatial.md) for drawing-unit sketches | `stale-calibration` when the drawing's hash or the calibration revision differs |

Another camera, image size, unit (`mm` is refused, not converted), handedness or calibration revision refuses the whole sketch with a reason. A rotation cue is never mapped: an image axis is not a robot axis. The `cartesianIntent` is always `refused`, because a sketch fixes no grasp, path, contact force or joint trajectory.

## Policies {#policies}

A policy profile (`docsvg sketch profile` prints the demo one) states what an adapter accepts and returns: primitives and relations, picture size and fit, action dimension and horizon, unit, normalisation, embodiment, environment, the freshness budget, the raster style and where the code, weights and licences come from. The demo profile is a description of the LIBERO setup of Action-Sketcher; it was not run.

| docsvg | Action-Sketcher answer key | Status |
|---|---|---|
| `box` | `bbox` | described, not verified against a run |
| `point` | `point` | described, not verified |
| `translation-arrow` | `arrow` | described, not verified |
| `rotation-cue` (axis x, clockwise) | `rotation_x_cw` | described, not verified; other axes unsupported |
| `path` | none | not encoded |
| relations, intent | none | the instruction goes in the prompt text |

`decode` turns a recorded response into one of `sketch-proposed` (a new revision, `model-proposed`, waiting for review), `action-candidate`, `no-result` or `rejected`. The response's `isAction` decides the mode; a mode token inside the text grants nothing. An action array returned with a reasoning step (the reference code returns zeros there) is discarded, not taken as a stop. A response for another session, request, observation or plan revision, another picture size, an action of another shape, unit, normalisation, embodiment or environment, a partial or malformed answer or an unknown key is rejected with its code.

## Receipts and recordings {#replay}

A validation issues a receipt: the content hash, observation, display asset revision, calibration and policy it rested on. Checking it later says `validated`, `superseded` (the plan was revised), `stale` (the observation, camera, display asset, calibration, policy or session changed, or the freshness budget ran out on the recording's clock) or `unresolved`; a new viewport alone keeps it valid. Commands carry an idempotency key: the same key again returns the first result, the same key with other content is a conflict, and a result after a cancel is discarded. Cancelling never means the robot stopped.

A recording is a sequence of sketches, validations, observations, calibrations, patches, policy requests, cancels, recorded responses, resolutions and round trips, each with the outcome it should have. `replay` checks them on the recording's clock; `metrics` measures round trips, overlay and policy picture agreement, reproducibility, the conflicts a recording caught and timings by size, measured on this machine. None of these is a robot success rate; `document_svg::action_sketch::metrics::summarize_runs` keeps simulation and real runs, and task and subtask success, apart when you have them.

## Pitfalls {#pitfalls}

> [!WARNING]
> A sketch is not an action. A box, point or arrow fixes no depth, grasp, path or force, and no adapter here turns one into a robot command. Hand a resolved sketch to your own planner and safety layer.

> [!WARNING]
> The Action-Sketcher mapping follows its published description and code and was not checked against a run of the model. The policy picture's colours and widths were not compared with its training data; set `verifiedAgainstTraining` only when you have.

> [!WARNING]
> An image coordinate is not a robot coordinate. Units are never converted and a rotation cue in the image is never taken as a robot axis; supply a calibration and read each place's status.

> [!WARNING]
> Two frames with the same file name or the same capture time are different observations. The source is identified by its SHA-256 and the observation by its id; a response or patch made on another one is rejected.

## Related pages {#related}

- [Floor plans to robot maps](spatial.md): the calibration `resolve --spatial` reads.
- [Robot work cards](work-cards.md): tasks whose steps rest on evidence in documents.
- [Work card drafts from a demonstration](demonstrations.md): a card or sketch drafted from a recording of a person showing the task.
- [SVG for AI prompts](ai.md): the read-only `validate_action_sketch` tool of the MCP server.
- [Features at a glance](capabilities.md): the `action_sketch` operation in each runtime.
