# Fit a motion to a reference video

`docsvg motion fit` brings the [motion](motion.md) of an SVG you have closer to a reference video. A model proposes keyframes, docsvg draws the SVG at the seconds of the video's frames and measures the difference, and the worst seconds go back to the model.

"Move it like this video" otherwise means writing keyframes by hand. Here only the motion changes; the drawing stays yours. docsvg does not rebuild shapes from the video, decodes no video and calls no model.

## Before you begin {#before}

- A still SVG whose moving parts have an `id`.
- Frames of the reference video as PNG in a folder with `frames.json`, which gives each its second. Any tool can take them out, such as ffmpeg:

```bash
mkdir reference
ffmpeg -i walk.mp4 -vf fps=10 reference/f%03d.png
```

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 0.0, "file": "f001.png"},
            {"timestamp_seconds": 0.1, "file": "f002.png"}]}
```

`recording_sha256` is the hash of the video file. At most 512 frames are read together.

## Start {#start}

```bash
docsvg motion fit round logo.svg --reference reference --output r0
docsvg motion fit context logo.svg r0/motion.json --reference reference \
  --previous r0 --output context.json
```

Without a motion, `round` starts with one that stands still, as long as the reference (or `--duration`). With one, name it after the SVG. Give `context.json` and the reference frames to your model; its `answer_schema` takes only elements of the SVG:

```json
{"schema": "document-svg/motion-fit-answer", "schema_version": "1.0",
 "motion_sha256": "…", "revision": "…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "tracks": [{"target": "mark", "property": "translate", "keyframes": [
   {"time": 0, "value": [0, 0], "easing": "ease-in-out"},
   {"time": 1, "value": [80, 0], "easing": "linear"}]}],
 "observations": [{"element_id": "mark", "seconds": 0.5, "center": [0.375, 0.5]}]}
```

A track replaces the one for the same element and property, an empty one removes it, and the rest stays.

## Measure a round {#round}

```bash
docsvg motion fit round logo.svg r0/motion.json --reference reference \
  --previous r0 --answer answer.json --output r1
```

```text
0.5 s: error 0.143, structure 0.857
0.6 s: error 0.121, structure 0.879
round 1: error 0.064 over 11 frame(s), best is round 1
```

| File | What it holds |
|---|---|
| `motion.json` | The motion of this round |
| `fit.json` | The difference at every frame, the worst seconds, the history and the best round |
| `drawn-0.500s.png` | The SVG at a worst second, to show the model beside the reference frame |
| `annotations.json` | The worst seconds as [annotations](annotations.md) waiting for a person |

Reference frames are not copied; the record holds their seconds and hashes.

Repeat `context` and `round` with the new folder as `--previous`. The record says when to `stop`: `within` when the mean error reaches `--within` (0.02), `max_rounds` after `--max-rounds` (8), and `no_improvement` when three rounds bring nothing better than the best. The best round is not always the last: take its `motion.json`. The exit status is 0 only for `within`.

## When the video looks different {#position}

`--by picture` compares the structure of the two pictures. With another color, background or style that says little. Then use `--by position`: the error is the distance between where the model saw each element's center (`observations`) and where docsvg draws it, in diagonals of the SVG.

```bash
docsvg motion fit round logo.svg --reference reference --by position \
  --start 2.4 --crop 0.25,0.25,0.5,0.5 --answer answer.json --output r1
```

`--start` is the second of the video at which the motion begins, and `--crop` the part of the frame that shows the drawing, as fractions of its width and height. Observations are kept from round to round.

## From Rust {#api}

```rust
use document_svg::motion::fit::{Setting, fit};

let made = fit(&Setting { motion: &motion, reference: &recording, /* … */ }, Some(&answer), &cancel)?;
println!("{} {:?}", made.record.error, made.record.stop);
```

There is no MCP tool. The schemas are `schemas/motion-fit-answer-1.0.schema.json` and `schemas/motion-fit-1.0.schema.json`.

## Not verified {#unverified}

This was tested with references drawn from known keyframes and made-up answers. No real video or model was used.

- How exactly a model reads the places and seconds of a video.
- How many rounds a real video takes, and what they cost.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A small error does not mean the same motion.** A small part that moves changes little of the picture, and between two frames nothing is measured. Take more frames where it moves fast, and look at the result.

> [!WARNING]
> **By position, docsvg believes the model.** The places in the video are as the model saw them. Only centers are compared, not turning or growing.

> [!WARNING]
> **A reference may belong to somebody else.** Decide whether you may use the video, and send it to a model, before you start.

## Related pages {#related}

- [Motion for SVG assets](motion.md): the motion format and export.
- [Show a model SVG motion as video](video-read.md): letting the model look at any second of the result.
- [Annotations](annotations.md): reviewing the worst seconds.
