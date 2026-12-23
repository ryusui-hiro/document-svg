# Show a model SVG motion as video

`docsvg motion read` answers a video reader's request (an interval, a frame rate, a size and a crop) from an SVG that moves, with frames drawn at their exact seconds and the interval's sound, without encoding a video.

A model that reads video in the app, such as GPT-6.3 Astra's `video_read` with `"execution": "client"`, chooses which seconds to look at and how closely, and looks again at a higher frame rate where something seems wrong. docsvg draws any second the way a browser shows it, so the SVG itself can be that video: a still SVG with a [motion document](motion.md), or an SVG that moves and plays sound as code (SMIL, CSS animation, `<audio>` with `<cosine>` and `<band>`). Timed findings the model reports come back as [annotations](annotations.md) for a person to review.

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- An SVG that moves: a still SVG with a motion document, or an SVG with its own animation or code audio.
- To talk to a model, your own app on the Responses API and the [function-tool bridge](responses-api.md). docsvg never calls a model and holds no key.

## Read a logo as video {#quick}

The repository's fixtures hold a logo with its motion (`tests/fixtures/motion/`):

```bash
docsvg motion read logo.svg logo.motion.json --metadata
docsvg motion read logo.svg logo.motion.json --start 0.5 --end 1.5 --fps 4 --output read-1
docsvg motion read logo.svg logo.motion.json --start 0.5 --end 1.0 --fps 10 \
  --crop 80,40,160,80 --size 640x320 --output read-2
```

```text
logo.svg: video docsvg-03163198115f025f3abd6092 of 2 s, 240 × 120 source pixels, 10 fps (frames), no sound
logo.svg: 4 frame(s) of [0.5, 1.5) s into read-1
```

`read-1` holds `frame-0001-0.500s.png` to `frame-0004-1.250s.png` and `read.json`, the record of what was returned. The same request can come as JSON, as a `video_read_call` carries it: `--request request.json` with `start_seconds`, `end_seconds`, `frames` (`fps`, `size`, `crop`), `audio` and `video_id`.

## Metadata {#metadata}

`--metadata` (`--json` for JSON) is what a reader asks for first:

| Field | What it says |
|---|---|
| `video_id` | `docsvg-` and 24 hex digits of `revision`. Give this to the model. A new SVG, motion or state is a new id |
| `revision` | SHA-256 over the asset's SHA-256, the motion's SHA-256 and the state |
| `duration_seconds` | A motion state's `duration`; for an SVG, until its last finite animation, caption or sound ends |
| `width`, `height` | Source pixels: the size `docsvg motion frames` draws without `--width` |
| `source_fps` | The motion's `fps`; 30 for an SVG, whose timeline is `continuous` (any second can be drawn) |
| `loop`, `loops_forever` | A looping state is one period. Animation that repeats forever counts one cycle, and the video is that window |
| `has_audio`, `audio` | Whether the SVG plays sound as code, its rate and length |
| `coordinates` | `source pixel`, `top-left`, the root `viewBox` and `user_to_source`, the map from user units to source pixels |
| `limits` | The caps of one read |

## Intervals, frames, crop and size {#read}

- **Time.** An interval is `[start, end)` in seconds from the start of the state or of the document's timeline: the end is never drawn. Frames are at `start + i / fps`, rounded to the microsecond, while before `end`; the first is always at `start`, and `timestamp_seconds` strictly increase.
- **The same pixels as `motion frames`.** A whole frame at the source size, or at a width with the source's shape, is byte for byte what `docsvg motion frames --at` draws at the same second: the same animated SVG, the same timeline evaluation and the same renderer.
- **Crop.** `frames.crop` is a rectangle of source pixels, `{x, y, width, height}` or `[x, y, width, height]`, from the top left. It must lie inside the source; nothing is clamped.
- **Size.** `frames.size` is the PNG's size: `{width, height}` (either may be left out, and the other follows the crop's shape), `[width, height]` or `"768x432"`. When the shape differs from the crop's, the crop is fitted inside without being stretched and the rest stays transparent; `render.content_box` in the record says where it landed and `render.scale` how many frame pixels a source pixel became.
- **Length.** Reads past `duration_seconds` are refused, not wrapped: for a looping state, `t = duration` shows `t = 0` again, which is why the end is exclusive.

## Sound {#sound}

When the SVG plays sound as code, the interval's sound comes as `audio.wav` (mono, 16-bit, the SVG's rate). It is decoded as `docsvg media --wav` decodes it, without running the file's script; the first sample is at `start_seconds` rounded to the nearest sample and it lasts `end - start`. After the sound ends the WAV is silent (`silent_padding_samples`). An interval shorter than 12.5 ms returns no sound, with a note. `--no-audio` (or `"audio": false`) leaves it out.

## Limits {#limits}

| Per read | Limit |
|---|---|
| Frames | 64 |
| Frames per second | 60 |
| A frame's side | 4,096 pixels |
| A frame | 8,294,400 pixels (3840 × 2160) |
| All frames together | 33,177,600 pixels |
| Sound | 60 s |

A read over a limit is refused with the reason and nothing is written: it is never made smaller, shorter or sparser on its own. The motion limits (asset and motion size, memory per frame) also apply. Scripts and event handlers in a motion asset are left out, a `<script>` in an SVG is never run, and an SVG the renderer refuses (an event attribute, an external reference) is refused rather than fetched or run.

## Records and revisions {#record}

`read.json` records what one read returned, with no time of day, so the same source and request give the same bytes:

- `video_id`, `revision` and `source` (`asset_sha256`, `motion_sha256`, `state`): the exact bytes read;
- `request`: the interval, `fps`, `size`, `crop` and `audio` as asked;
- `render`: the source size, frame size, crop, `content_box`, `scale`, a transparent background and the renderer with docsvg's version;
- `frames`: `sequence`, `timestamp_seconds` and the SHA-256 of each PNG;
- `audio`: `start_seconds`, `end_seconds`, `rate`, `samples`, `silent_padding_samples` and the WAV's SHA-256;
- `notes`: what was not followed or left out.

A request whose `video_id` is not the source's current one is refused: the SVG, the motion or the state changed since that id was given.

## Timed findings as annotations {#findings}

Ask the model to report what it saw in `schemas/motion-video-findings-1.0.schema.json` (every field required, optional ones `null`, so it works for structured outputs in strict mode), then save it:

```bash
docsvg motion findings logo.svg logo.motion.json --findings findings.json \
  --read read-1 --read read-2 --output annotations.json
```

```json
{"schema": "document-svg/motion-video-findings", "schema_version": "1.0",
 "video_id": "docsvg-03163198115f025f3abd6092", "revision": "0316…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "findings": [{"id": "fade", "start_seconds": 0.6, "end_seconds": 0.8,
   "text": "The word bars appear before the mark has grown.",
   "label": "timing", "element_id": "word", "confidence": null}]}
```

- Each kept finding becomes an annotation with one `TimeRangeSelector` of the model's own seconds, `origin.type` `ai` and review `needs_review`. Its evidence lists the returned frames and sound in `[start, end)` with their SHA-256.
- A finding in which no returned frame or sound falls is dropped as `not_shown`; one past the end as `outside_video`; an empty or reversed one as `invalid`. Times are never moved to the nearest frame.
- Findings whose `video_id` or `revision` is not the source's current one are `stale`: nothing is written and the exit status is 1. `--into SIDECAR` adds the annotations to an existing sidecar only when it belongs to the same revision.

## From the Responses API {#bridge}

The [function-tool bridge](responses-api.md) answers `video_read_call` items:

```python
video = ask({"op": "video", "path": "logo.svg", "motion_path": "logo.motion.json"})["video"]
# Give video["video_id"] and the metadata to the model; then, for each answer:
answer = ask({"op": "call", "items": output})
conversation += answer["input"]          # video_read_call_output and video_metadata_call_output items
records += answer.get("video_records", [])
```

Start it with `docsvg mcp --transport responses --send-images` so the frames are sent, and `--send-audio` for the sound; without them they stay behind, as for every tool, and the output is a line saying so.

The answer has the shape of OpenAI's guide: `output.frames` lists `timestamp_seconds` and `image_url` (a PNG data URL), and `output.audio` holds `start_seconds` and `audio_url` (a WAV data URL). `modalities` in the call decides which of the two are returned. A read that cannot be answered is still `completed`, with the reason as a string. A `video_metadata_call` is answered with the length, size, frame rate and whether there is sound. A `video_read_call` that names a `video_id` the bridge did not register is listed in `ignored` and left to your app. With `--call-log`, a call resent after a timeout is answered from the log, not drawn again. `video_records` holds each read's record, for `docsvg motion findings`.

## From Rust and over MCP {#api}

```rust
use document_svg::motion::{Cancel, Limits};
use document_svg::motion::video::{ReadRequest, VideoLimits, VideoSource};

let source = VideoSource::open(&svg_bytes, Some(&motion_bytes), None, &Limits::default())?;
let metadata = source.metadata(&VideoLimits::default());
let (request, _ignored) = ReadRequest::from_value(&serde_json::json!({
    "start_seconds": 0.5, "end_seconds": 1.5, "frames": {"fps": 4, "size": "768x432"}
}))?;
let read = source.read(&request, &VideoLimits::default(), &Cancel::new())?;
```

`annotate_findings` and `merge_into` do what `docsvg motion findings` does. Over MCP, the read-only tool `read_motion_video` takes `path` or `svg`, `motion` or `motion_path`, `state` and `action` `metadata`, `read` (the request's fields) or `findings` (`findings` with `reads` or `read_paths`), and writes nothing. The capability table lists it as `video_read`.

## What is not verified {#unverified}

This was built from the published description of `video_read` and checked with fake calls written in its shape, without an API key or a network. The repository has a kit that tries it on the real API with your own key ([how to run it](https://github.com/ryusui-hiro/document-svg/blob/main/docs/LIVE_CONFORMANCE.md)); no run with a key has been recorded yet:

- That the API sends and takes the items as its guide shows them. The guide gives no example of `frames.crop` (docsvg reads `{x, y, width, height}` and `[x, y, width, height]`) or of the `video_metadata_call` item (docsvg expects `call_id` and `video_id`).
- How many frames one output may hold.
- The highest frame rate and shortest interval the reader asks for, and whether frames at uneven intervals are accepted.
- Whether a `video_id` with no video file behind it, described by metadata alone, is accepted.
- How precisely the model's times in its findings match frame times.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Frames are drawn by docsvg's timeline, not by a browser.** What [the timeline](ai.md#code-media) does not follow (event-based begins, `animateMotion` along a path, scripts) is listed in the notes and missing from the frames. Read the notes before trusting a finding about such a part.

> [!WARNING]
> **A finding is a proposal.** It is saved for review with the frames it rests on, not applied to the SVG or the motion. Check it against the frames before you change anything.

> [!WARNING]
> **The sound's background noise is not the file's own.** `<band>` noise follows each band's level but not the unpublished random sequence the file's script plays, so the noise differs sample by sample from a browser.

> [!WARNING]
> **What your app sends leaves your computer.** Frames and sound go to the model only when your app puts them in a request; read the bridge's `report` for their size first.

## Related pages {#related}

- [Fit a motion to a reference video](motion-fit.md): keyframes proposed by a model and measured against a video.
- [Motion for SVG assets](motion.md): the motion document, states and `docsvg motion frames`.
- [SVG for AI prompts](ai.md#code-media): SVG that moves and speaks as code, and `play_media`.
- [The docsvg tools from the OpenAI Responses API](responses-api.md): the bridge, what leaves your computer and the call log.
- [Annotations](annotations.md): the annotation contract, `TimeRangeSelector` and review.
- [Robot recordings on the floor plan](robotlog.md): the same read request, answered from a robot's camera recording.
