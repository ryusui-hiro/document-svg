# Observations on equipment drawings

`docsvg binding` ties the gauges, displays and valves on an equipment drawing to equipment and data points, shows recorded field observations on the drawing, and keeps track of which points need to be observed again.

A binding document says which element of the drawing (found by the SDK's [selectors](annotations.md), usually the instrument tag printed on it) is which data point of which equipment, in what unit, and what range or states are normal. `binding evaluate` applies observations (values, states, the time they were taken and received, pictures and where each value came from) and draws every bound element in the colour of its state over the page. Points whose reading is missing, unreadable, old, in a unit that cannot be converted, or that cannot be found on the drawing are told apart from values and get a re-observation request. When the drawing is revised, `binding reanchor` carries the bindings over and holds back the ones a person has to place again.

## Before you begin {#before}

- `docsvg` on your `PATH`. See [Installation](installation.md#cli).
- A drawing docsvg reads: SVG, PDF or another format. SVG and PDF do not keep their element ids through conversion, so bindings find elements by the instrument tag text, as a `TextQuoteSelector`.
- Observations as JSON Lines, one per line, from your patrol, historian or test data. docsvg reads them; it does not talk to robots, cameras or reading models.

## Show observations on a drawing {#evaluate}

```bash
docsvg binding evaluate binding.json --drawing skid-rev-a.svg \
  --observations observations.jsonl --now 2026-12-01T10:00:00Z \
  --capability gauge-photo --output state
```

```text
4 binding(s) at 2026-12-01T10:00:00Z: 1 missing, 1 ok, 1 stale, 1 unreadable; 3 re-observation request(s) ready, 0 held; drawing current; written to state
  PG-101           unreadable   unreadable (glare) (inferred)
  LG-201           stale        55 % (inferred)
  TI-301           ok           61.2 degC (device_reported)
  XV-401.position  missing      no observation (no observation)
  set aside obs-030: foreign_site
```

The folder holds:

| File | What it is |
|---|---|
| `state.json` | Per binding: where the element is, its state, the value in the binding's unit, the observation used with its times, provenance, pictures and calibration revision, its age, and the last usable value when the current reading is not usable. Also the observations set aside and why. |
| `requests.json` | The re-observation requests, ready or held. |
| `overlay-page-0001.svg` | The page, unchanged, with each bound element outlined in the colour of its state and labelled with its value, provenance and age. An inferred value is labelled `estimated`, and a reading from a recording gives its time (`video 0:12–0:14.5`). Dashed outlines are inferred or stale readings; bindings that could not be placed are listed at the foot. |
| `annotations.json` | The same states as an SDK annotation sidecar, for `docsvg annotate` and other SDK clients. |

`docsvg binding check binding.json --drawing skid-rev-a.svg` checks the document and finds each element without any observations.

## The binding document {#document}

```json
{
  "format": "document-svg/observation-binding", "version": "1.0",
  "binding_revision": 3, "site": "plant-a",
  "drawing": {"document_id": "pump-skid-1", "source_sha256": "61837d7b…", "display_revision": "Rev A"},
  "view": {"revision": "thresholds-2", "stale_after_seconds": 3600, "locale": "en"},
  "bindings": [{
    "binding_id": "b-pg-101", "equipment_id": "P-101", "point_id": "PG-101",
    "selectors": [{"type": "TextQuoteSelector", "exact": "PG-101"}],
    "kind": "number", "unit": "kPa", "decimals": 0, "expected": {"min": 300, "max": 500},
    "observe_with": "gauge-photo",
    "basis": {"method": "tag-text", "confirmed": true, "by": "inspector-1"},
    "revision": 2
  }]
}
```

- **Revisions.** The drawing's SHA-256 and printed revision, the set of bindings (`binding_revision`), each binding (`revision`) and the view settings (`view.revision`) each have their own. A new reading changes none of them; a new threshold changes only the view's.
- **Site.** Equipment ids belong to a site. An observation from another site is set aside, even when its equipment id is the same.
- **One point, one element.** Two bindings for the same equipment and point are an error. A tag that matches more than one place on the drawing is ambiguous and stays unresolved: nothing is guessed.
- **States.** A `state` binding lists its `states` and the `expected_states`; a reading outside the list is unreadable, one outside the expected states is `unexpected_state`.

The schema is `schemas/observation-binding-1.0.schema.json` (`docsvg binding schema`).

## Observations {#observations}

```json
{"observation_id": "obs-001", "site": "plant-a", "equipment_id": "P-101", "point_id": "PG-101",
 "observed_at": "2026-12-01T09:40:00Z", "received_at": "2026-12-01T09:40:05Z", "clock": "synced",
 "camera_id": "arm-cam", "evidence": [{"kind": "image", "uri": "images/obs-001.jpg"}],
 "value": 4.05, "unit": "bar", "provenance": "inferred", "confidence": 0.82,
 "source": {"adapter": "recorded", "device": "patrol-1", "model": "gauge-reader"}}
```

`provenance` says where the value came from: `measured` (a calibrated sensor), `device_reported` (read out from a digital device), `inferred` (estimated from an image, for example by a model) or `manual`. It is kept on the state, the overlay and the sidecar. `status` other than `ok` (`unreadable`, `no_image`, `glare`, `occluded`, `target_not_found`, `unit_unknown`) carries no value, and no state is ever shown as zero.

Evidence from a recording names the stretch it rests on: `{"kind": "video", "uri": "round-12.mp4", "sha256": "<the recording's SHA-256>", "start_seconds": 12.0, "end_seconds": 14.5}`; the recording itself is never embedded. `notes` keeps remarks such as a sound heard or a value that was dropped, and is never a value. Both fields are optional, so observation files written before them read unchanged.

## States and the order of readings {#states}

| State | Has a value | Means |
|---|---|---|
| `ok` | yes | Within the expected range or states. |
| `out_of_range`, `unexpected_state` | yes | Outside them. |
| `stale` | yes, marked stale | Older than `stale_after_seconds`. |
| `missing` | no | No observation of the point. |
| `unreadable` | no | The latest observation could not be read; `last_valid` keeps the last usable value apart. |
| `unit_mismatch` | no | No unit, an unknown unit or one of another kind (a level in metres for a percentage). |
| `unresolved` | not drawn | The element was not found, or found more than once, or the drawing is not the revision the bindings were made on. |

The current reading is the observation with the latest `observed_at` from a clock not known to be wrong, ties broken by arrival and then id. An observation that arrives late but was made earlier does not replace a newer one; it is listed in `arrived_late`. Only when no observation of a point has a usable observation time does arrival decide, and the state says so. `--now` sets the time readings are judged at; observations received after it are left out, so a recorded stream can be replayed to any moment. Without it, the latest `received_at` is used. Units are converted by a fixed table (pressure, temperature, length, ratio, flow, frequency, voltage, current) and checked apart from how confident the reading was.

## Carry bindings to a new drawing revision {#reanchor}

```bash
docsvg binding reanchor binding.json --from skid-rev-a.svg --to skid-rev-b.svg \
  --display-revision "Rev B" --output binding-rev-b.json
```

```text
2 resolved, 1 orphaned, 1 ambiguous of 4; binding revision 3 -> 4; written to binding-rev-b.json
```

Each binding is moved with the SDK's re-anchoring (source ids, element ids, text, then unchanged geometry) and resolved again on the new revision. A binding found in one place moves; one that is gone (`orphaned`) or found in several places (`ambiguous`) keeps its old selectors, is marked unconfirmed and gets an `anchor_review` with the candidates, so its readings show as unresolved until a person picks the element. Every binding's revision goes up. The exit status is 1 when any binding needs a person.

## Re-observation requests and results {#requests}

A request names the site, binding, equipment and point, why it is asked for (`missing`, `unreadable`, `unit_mismatch`, `stale`, `out_of_range`, `unexpected_state`), the kind, unit and capability needed, the binding revision and drawing it was made for and the observations before it. Its id is a hash of those, so evaluating again gives the same id rather than a new request. A request is `held` when the element is unresolved, the mapping unconfirmed, the drawing changed, or the executor lacks the capability (`--capability`).

```bash
docsvg binding reconcile --binding binding-rev-b.json --ledger ledger.json \
  --requests state/requests.json --results results.jsonl --output ledger.json
```

The ledger matches results to requests by id. A request submitted again and a result reported twice count once; a different result for the same request is added beside the first; results for unknown requests are kept apart. A request whose binding now has another revision, another drawing or no longer exists is `superseded` and is not to be sent; results that still arrive for it are recorded with their observations. A result is a line such as `{"request_id": "rq-…", "status": "completed", "observation_ids": ["obs-101"], "reported_at": "…", "binding_revision": 3}`; the executor that carries out the request, and the observations it brings back, are yours.

## Readings from an inspection video {#video}

A model that can watch a recording of an inspection round (find where each gauge is in view, look again at a higher frame rate or a crop, hear an alarm) can read the gauges of a drawing for you. docsvg writes the question, turns the answers into observations and evaluates them as any others; it calls no model and never reads, uploads or embeds the video.

```bash
docsvg binding video-question binding.json --recording round-12.mp4 \
  --duration-seconds 180 --output question.json
```

The question lists per point the tag printed on the drawing, the equipment, the label, the unit and, for a state point, every state it may take. It **never** holds the normal range or the normal states, so the reading is not pulled towards them; a test checks this. It also holds fixed instructions (`prompt_version`) and the answer's schema (`docsvg binding schema --readings`, `schemas/inspection-video-readings-1.0.schema.json`: every field required and optional ones `null`, for strict Structured Outputs). `--recording` is only hashed; `--recording-sha256` gives the hash instead. `--requests state/requests.json` asks only about the points of ready requests: the next round.

Your app sends the question and the video to the model, only when you decide the recording may leave the site. Each reading in the answer is a point, a value and unit or a status (`glare`, `occluded`, `unreadable`, `no_image`, `target_not_found`, `unit_unknown`), the confidence, whether it was seen or only heard, and `evidence` with `start_seconds` and `end_seconds`; sounds go in `audio_cues`.

```bash
docsvg binding import-video binding.json --answers answers.json \
  --recording round-12.mp4 --question question.json \
  --started-at 2026-12-01T09:55:00Z --clock synced --received-at 2026-12-01T09:58:00Z \
  --model video-reader --run-id run-1 --output video-obs.jsonl --report import.json
```

```text
6 reading(s): 4 observation(s) (3 value(s), all inferred; 1 status(es)), 2 dropped, 0 point(s) not answered, 3 sound(s) kept as notes; written to video-obs.jsonl
  dropped #1 "PG-101": only heard: kept as a note, since a sound is never taken as a value
  dropped #5 "PI-999": the binding has no such point or tag
```

- **Every value is `inferred`**, whatever the answer says, with `source` holding the adapter (`inspection-video`), the model and the run id.
- **Time.** `observed_at` is `--started-at` plus the reading's `start_seconds`, with the recorder's `--clock`. An `unsynced` clock is kept out of ordering as for any observation; without `--started-at` there is no `observed_at` and readings are ordered by arrival.
- **Nothing is made up.** A point the binding does not have (by point id or tag), a reading with no seconds or past `--duration-seconds`, and a value only heard are not observations; the report lists them under `dropped` with the reason. A point asked about and not answered gets no observation, so it shows as `missing` or its last reading; the report lists it under `not_answered`. A value given with a status other than `ok` is dropped, `ok` with no value becomes `unreadable`, an unknown status becomes `unreadable`, and each of these is written in the observation's `notes`. A value in a unit that does not convert is left for `evaluate` to call `unit_mismatch`.
- **Sounds are notes.** An alarm, an unusual noise or someone reading a gauge aloud is kept in the report and in the `notes` of that point's observations, never as a value.

Then evaluate as usual. The overlay labels each value `estimated` with its video time (`ok · estimated · video 0:12–0:14.5 · 4 min ago`), keeps inferred outlines dashed, and writes `data-video-start-seconds`, `data-video-end-seconds` and `data-video-sha256`; `annotations.json` cites the stretch as `media_time_range` evidence.

```bash
docsvg binding video-requests binding.json --state state/state.json --output film-next.json
```

lists the re-observation requests as the instruments to film on the next round, ready ones first, each with its tag and where in the last recording it was read (`last_seen`). They are still requests for an observation: they never command equipment or move a robot.

## From Rust and AI agents {#api}

```rust
use document_svg::binding::{self, EvaluateOptions};

let document = binding::parse_document(&std::fs::read_to_string("binding.json")?)?;
let drawing = binding::index_drawing("skid-rev-a.svg".as_ref(), &document)?;
let observations = binding::read_records("observations", &std::fs::read_to_string("obs.jsonl")?)?;
let evaluated = binding::evaluate_drawing(&document, &drawing, &observations, &EvaluateOptions::default())?;
for state in &evaluated.evaluation.states {
    println!("{} {} {}", state.point_id, state.state.name(), state.display);
}
```

`binding::reanchor_bindings` and `binding::reconcile` are the other two steps; `binding::video_question`, `binding::import_readings` and `binding::video_requests` (module `binding::video`) are the inspection video's. `binding::adapter` holds the `ObservationSource` and `ReobserveExecutor` traits, the recorded JSONL adapter and deterministic fakes for tests. `docsvg mcp` offers `evaluate_bindings`, which returns the overlay as a picture and the evaluation as JSON and writes nothing.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Requests ask for an observation, nothing more.** Neither the evaluation nor a request commands equipment or moves a robot. Deciding whether and how to carry out a request, and with what safety checks, is the executor's job outside docsvg.

> [!WARNING]
> **Drawing positions are not plant positions.** A box on the drawing is where the symbol is printed, not where the instrument is. Reach the instrument through its equipment id and your own ledger or map.

> [!WARNING]
> **An inferred value is an estimate.** A value read from a picture can be wrong even when it is within range. Its provenance, confidence and picture are kept so a person can check it; docsvg does not judge how well it was read.

> [!WARNING]
> **A model's reading of a video is not verified here.** No model was run for these tests: the answers are fake. How long or large a recording a model takes, and how well it reads gauges through camera shake, reflections or a dirty glass, are not known; do not take the confidence as accuracy. Send a site's recording to an outside service only when your organisation allows it and you mean to.

> [!WARNING]
> **Only real-world tests show real-world behaviour.** docsvg is tested with synthetic drawings, recorded observations and fake executors. Robot, camera and model integrations, clock synchronisation in the field and calibration are not verified here.

## Related pages {#related}

- [Anchors and annotations](annotations.md): the manifest, selectors and re-anchoring the bindings are built on.
- [SVG for AI prompts](ai.md): `evaluate_bindings` and the other MCP tools.
- [Command line](cli.md): every other command and option.
- [Production templates from data](templates.md): the typed values and locale formatting numbers are written with.
