# Motion for SVG assets

docsvg adds editable motion to a still SVG: a logo that assembles itself, an icon with idle, success and error states, a caption bar that slides in.

The motion lives in its own JSON file, bound to element ids of the SVG. Recolour the SVG or replace its text and the motion still applies; rename or swap a part and `docsvg motion validate` names the binding that no longer resolves. One state at a time is exported as animated SVG for the web or as Lottie for apps and games, and every frame docsvg draws comes from the same evaluation a browser plays.

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- A still SVG whose moving parts have ids, such as `<g id="mark">`. Give a part its own group when it should move on its own.
- The schema, to write motion by hand or with a model: `docsvg motion schema` prints `schemas/motion-1.0.schema.json`.

## Make a logo move {#quick}

The repository's fixtures hold a logo, an icon and a Japanese caption bar with their motion (`tests/fixtures/motion/`):

```bash
docsvg motion validate logo.svg logo.motion.json
docsvg motion frames logo.svg logo.motion.json --output frames --at 0,0.5,1,2
docsvg motion export logo.svg logo.motion.json --output logo-animated.svg
docsvg motion export logo.svg logo.motion.json --output logo.json --format lottie --state idle
```

A motion document names the asset's ids under `bindings` and moves them in `states`:

```json
{
  "motion": "1.0",
  "timeBase": "seconds",
  "units": {"time": "s", "length": "user", "angle": "deg"},
  "fps": 30,
  "bindings": {"mark": {"origin": [60, 60]}, "word": {}},
  "initial": "assemble",
  "states": {
    "assemble": {"duration": 2, "next": "idle", "tracks": [
      {"target": "mark", "property": "scale", "keyframes": [
        {"time": 0, "value": 0, "easing": "ease-out"}, {"time": 1, "value": 1}]},
      {"target": "word", "property": "opacity", "keyframes": [
        {"time": 0.5, "value": 0}, {"time": 1.5, "value": 1}]}
    ]},
    "idle": {"duration": 2, "loop": true, "tracks": [
      {"target": "mark", "property": "rotate", "keyframes": [
        {"time": 0, "value": 0, "easing": "ease-in-out"}, {"time": 1, "value": 10, "easing": "ease-in-out"}, {"time": 2, "value": 0}]}
    ]}
  }
}
```

## Asset, motion and app states {#format}

Three things are kept apart:

| Part | Where | What it holds |
|---|---|---|
| Asset | the SVG | Shapes, colours and text. It never runs code: scripts and event handlers are reported and left out of every export. |
| Motion | `bindings` and `tracks` | Which element (by id) moves, about which point, with which keyframes and easing. |
| App states | `states`, `initial`, `transitions` | Named clips such as `idle`, `success` and `error`, and which host event moves from one to the next. |

A track moves one property of one bound element:

| Property | Value | Unit |
|---|---|---|
| `translate` | `[x, y]` | user units of the element's content, inside its own `transform` |
| `rotate` | a number | degrees; positive turns clockwise on screen |
| `scale` | a number or `[x, y]` | factor; 1 is as drawn |
| `opacity` | a number | 0 (transparent) to 1; it replaces the element's own opacity |

Rotation and scale turn about the binding's `origin`, `[x, y]` in the element's content units or `center` for the middle of its box. `easing` on a keyframe says how the value moves to the next one: `linear` (the default), `ease`, `ease-in`, `ease-out`, `ease-in-out`, `hold`, or `{"cubicBezier": [x1, y1, x2, y2]}` with all four numbers from 0 to 1. Shape morphing, rigs and effects are not part of version 1.0.

## Times and boundaries {#timing}

Every rule is written out so a frame at a given second is the same everywhere:

- Times are seconds from the start of a state. Keyframe times run from 0 to the state's `duration`, each later than the one before.
- At a keyframe's own time, its value shows. A `hold` keyframe keeps its value until the next keyframe's time, then jumps.
- Before the first keyframe the first value holds; after the last, the last value holds.
- A state that does not loop holds its value at `duration` from then on. With `next`, the host's player moves on to that state when it ends.
- A state with `"loop": true` shows at second `t` what it shows at `t` modulo its duration, so at exactly the duration it shows its start again.

Nothing depends on the wall clock or on random numbers: the same document, asset and second always give the same frame.

## App states and host events {#states}

The asset does not listen for clicks. The host (a web page, an app, a game) passes events in, and `transitions` say where each one leads; `"from": "*"` matches any state.

```json
"transitions": [
  {"from": "idle", "event": "succeed", "to": "success"},
  {"from": "*", "event": "reset", "to": "idle"}
]
```

In Rust, `Player` follows them: `send("succeed")` switches state and starts it at 0 s, `advance(seconds)` moves time on and follows `next`, and `sample()` returns where every bound element is.

## Speed, amplitude, colour and text {#edit}

Each of these keeps the bindings, so the motion still applies afterwards:

```bash
docsvg motion export caption.svg caption.motion.json --output caption-fast.svg \
  --speed 2 --amplitude 0.5 --recolor "#14213d=#7b1e3c" --text name="佐藤 太郎"
```

- `--speed 2` plays twice as fast: every duration and keyframe time is halved.
- `--amplitude 0.5` moves half as far: translations and rotations are halved and scales move half as far from 1. Opacity stays.
- `--recolor FROM=TO` changes every fill, stroke, stop and flood colour equal to `FROM`, in attributes, style attributes and style sheets.
- `--text ID=TEXT` replaces the words of a text element; its id and attributes stay.

The same edits are `Motion::set_speed`, `Motion::set_amplitude`, `recolor` and `replace_text` in Rust. When a part's id changes in the asset, `Motion::rename_target` moves its binding.

## Frames and preview {#frames}

`docsvg motion frames` writes one PNG per moment, with a transparent background wherever the asset draws nothing. Without `--at` it draws every `1/fps` seconds to the end (a looping state stops before its end, which shows its start again).

The frames are drawn from the animated SVG the export writes, by the evaluator `docsvg media` and `docsvg check --at` use. A browser playing that SVG and a frame drawn by docsvg read the same keyframes with the same boundary rules and easing curves, so a preview and a rendered frame agree. Frames use the fonts installed where they are drawn: install a Japanese font (such as Noto Sans CJK) to draw Japanese text.

### Index frames for editing or review {#frame-index}

`docsvg motion frames caption.svg caption.motion.json --output review --at 0.4001,0.4002,1 --index`

Use a new or empty directory. Only after every PNG succeeds does `--index` publish `frames.index.json` (schema `document-svg/motion-frame-index`, version `1.0`). If a run stops, partial PNGs can remain; retry in a fresh directory. Even a plain rerun refuses a directory with this index to avoid invalidating it.

Use each entry's one-based `sequence`, numeric `seconds`, relative `png` and byte `sha256`, not the rounded filename. Explicit `--at` keeps order and repeats. Otherwise the rate comes from the motion or an override such as `--fps 24` (not with `--at`). These are sample times in the edited state, not video timestamps or display intervals. The index records both input-file hashes, the state and loop, canvas, render options (including replacement text) and notes. Review before sharing. No video is encoded or uploaded.

The index follows `schemas/motion-frame-index-1.0.schema.json` (`docsvg motion schema --frame-index`). `seconds` is written as the shortest decimal that reads back to the exact time drawn, so `--at` with that value draws the same PNG; at `--fps 3` the second frame is `0.3333333333333333` while its name shows `0.333s`. `sampling` is `{"mode":"fps","fps":…,"source":"motion"|"override"}` for evenly spaced samples or `{"mode":"explicit"}` for `--at`, which records no rate: a video length or frame rate is never derived from explicit seconds. `generator` names the docsvg version (pixels can also change with the installed fonts), and `edit_notes` says what each edit changed, such as how many uses of a colour were recoloured. Without `--index`, the PNG names, pixels and output are unchanged.

### Check feedback against a frame index {#review}

Use the index above to make a template. Put this object in its empty `observations` array, then run the second command.

```bash
docsvg motion review caption.svg caption.motion.json review/frames.index.json --template > notes.json
docsvg motion review caption.svg caption.motion.json review/frames.index.json notes.json
```

```json
{"start_seconds":0.4001,"end_seconds":0.4002,"element_id":"label","evidence":"Name clipped by the plate","review_state":"pending"}
```

The interval includes its start, not its end. Here only sequence 1 matches. Sample order and repeats are preserved; no nearest-frame, loop or frame-rate inference. A match means a unique supported source SVG ID and indexed sample, not proof of visibility. Missing, ambiguous or unknown IDs, definitions and intervals without samples stay `unresolved`. Changed index, SVG or motion bytes give `stale` and no links. Both exit 1.

Only `index_sample_seconds` are supported, not video PTS. The command checks SHA-256 identities, not authenticity or current PNG/video contents. It never opens paths in the index. Keep observations (1–128, review up to 1 MiB) separate from optional `suggested_edit` text. The `review_state` is `pending`, `accepted` or `rejected`; none applies an edit. Output is local JSON on stdout.

#### Notes taken while watching a video {#review-video}

When someone watches an encoded video, their times are video times. Carry each end of a note's interval to the index sample of the frame the video shows at that time, then review as above. For a constant-rate video encoded from the indexed PNGs in index order, frame *k* is shown from the *k*-th sample's `seconds`. The CI job `motion-mp4.yml` checks this with one synthetic MP4 (`scripts/check-motion-mp4.py`, which needs ffmpeg and ffprobe; docsvg does not): every frame's presentation time equals its sample's `seconds` and holds that PNG's pixels, a note from 0.45 to 0.7 s on `label` links samples 5 to 7, a misspelt id stays `unresolved`, and a new revision of the asset gives `stale`. A video that was re-timed, cut or encoded at another rate breaks that correspondence; docsvg does not read the video to find out.

## Export: animated SVG and Lottie {#export}

Each export writes one state and reports what it moved, what it dropped and what it drew differently. Neither claims a full copy.

| Effect | Animated SVG (SMIL) | Lottie JSON |
|---|---|---|
| Translate, rotate, scale, opacity | Yes, as `<animateTransform additive="sum">` and `<animate>` | Yes: a null layer per moving part carries its motion; opacity on its shape layers |
| Easing and `hold` | `keySplines`; a hold is a step of no length | Bezier in and out handles; hold keyframes |
| Text | Stays text, drawn with the viewer's fonts | Outlines in the fonts present at export; no longer editable text |
| Gradients | Kept | One flat colour, the mean of the stops (reported) |
| `clip-path` | Kept | One level, as masks. A clip set around a moving part moves with it in Lottie (reported) |
| Masks, filters, blend modes, images | Kept | Left out (reported) |
| CSS `@keyframes` already in the asset | Keep playing beside the motion | Left out |
| Scripts and event handlers | Left out | Left out |
| App states | One state per file | One state per file; no state machine |
| Loop | `repeatCount="indefinite"` | A player setting; the file has no loop flag |

A `.json` output name picks Lottie; `--format` picks either explicitly. Video output is not provided: draw frames and encode them with your own tool.

## Where it plays {#support}

| Target | Animated SVG | Lottie |
|---|---|---|
| Chrome, Edge, Firefox, Safari (desktop and mobile) | Plays in `<img>`, `<object>` and inline SVG | With lottie-web or a dotLottie player |
| iOS and Android apps | Not in native image views; use a web view | lottie-ios, lottie-android |
| Games and native engines | Rarely supported | Skottie (Skia), rlottie and engine plugins |
| Streaming overlays (OBS browser source) | Plays | With a web player page |
| PNG, PDF and Office copies | The first moment only, still | Not read |

Browsers and the Lottie players play these in real time. docsvg's own frame drawing runs on the CPU for previews, checks and video pipelines; it is not a real-time player.

## Limits {#limits}

Every call is bounded: states up to 600 s, up to 120 fps and 3,600 frames per call, 4,096 tracks and 100,000 keyframes, frames up to 8,192 pixels a side and 16.7 million pixels, about 512 MiB per frame, assets up to 32 MiB, motion files up to 4 MiB and exports up to 64 MiB. In Rust, `Limits` sets them and a `Cancel` flag set from another thread stops `render_frames` before the next frame.

## Motion from a model {#adapters}

Generating motion from a prompt, building a target video or fitting shapes with a differentiable renderer happens outside docsvg, behind the `MotionAdapter` interface. The core only checks: `adapter::propose` parses what an adapter returns and validates it against the asset, so a proposal that binds missing ids, breaks a limit or is not JSON is reported, not played. It also counts bindings, tracks, keyframes and bytes so adapters can be compared; the host measures time.

`FakeAdapter` answers without a model, from keywords in the prompt, so CI runs the whole path offline:

```bash
docsvg motion draft icon.svg --prompt "bounce on success" --state success --duration 0.8 --id check --output draft.json
docsvg motion validate icon.svg draft.json
```

## From Rust and over MCP {#api}

```rust
use document_svg::motion::{self, Cancel, FrameOptions, Limits, Motion};

let asset = std::fs::read_to_string("logo.svg")?;
let motion = Motion::from_json(&std::fs::read_to_string("logo.motion.json")?)?;
let report = motion::validate(&motion, &asset, &Limits::default());
assert!(report.ok(), "{}", report.summary());
let at_one = motion::sample(&motion, None, 1.0)?;
let svg = motion::export_svg(&motion, &asset, Some("idle"), &Limits::default())?;
let lottie = motion::export_lottie(&motion, &asset, None, &Limits::default())?;
motion::render_frames(&motion, &asset, &FrameOptions::default(), &Limits::default(),
    &Cancel::new(), |frame| { std::fs::write(format!("f{}.png", frame.index), &frame.png).ok(); Ok(()) })?;
```

Over MCP, the `animate_svg` tool takes `action` (`validate`, `sample`, `frames` or `export`), the asset as `svg` or `path`, the motion as `motion` or `motion_path`, and the same speed, amplitude, recolour and text edits. It writes nothing to disk: exports come back as text.

To let a model look at the motion itself, choosing the seconds, frame rate, size and crop, read the state as video with `docsvg motion read` or the `read_motion_video` tool: see [Show a model SVG motion as video](video-read.md).

## Pitfalls {#pitfalls}

> [!WARNING]
> **Keep ids stable.** The motion finds parts by id. A design tool that renames ids on export breaks every binding; `docsvg motion validate` names each one and suggests the closest id.

> [!WARNING]
> **Give text an origin in numbers.** `"origin": "center"` is measured on the asset as drawn, and text depends on the fonts present. Numbers give the same turn everywhere.

> [!WARNING]
> **Lottie is a subset.** Read the `dropped` lines of every Lottie export and compare it with drawn frames before shipping it.

> [!WARNING]
> **An overshooting curve is refused.** SMIL `keySplines` cannot go outside 0 to 1, so a `cubicBezier` such as a back-out bounce is a validation error; add a keyframe past the target instead.

## Related pages {#related}

- [Fit a motion to a reference video](motion-fit.md): keyframes proposed by a model and measured against a video.
- [Show a model SVG motion as video](video-read.md): a state read as video by a model, without encoding one.
- [SVG for AI prompts](ai.md#code-media): Playing back SVG that already moves, with `docsvg media` and `check --at`.
- [Command line](cli.md#ai): Every command for agents.
- [Use SVG on the web](web.md): Showing SVG safely in a page.
- [Rust](rust.md): The library the `motion` module is part of.
