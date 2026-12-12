# Simulation tests from a drawing

`docsvg simtest` turns regions, keep-out areas, targets and paths drawn in an SVG into a test contract for a virtual MCU and a physical model, refuses a contract that does not fit the simulator before anything runs, and judges the run pass, fail or unknown with evidence that points back at the drawing's elements.

A contract keeps apart where each condition came from (the SVG element id and the drawing's revisions), the frame its lengths are in, the scenario (model, firmware, initial state, sensor channels and events), what is expected, and which simulator may run it with which seed, clock step and limits. The run itself is a trace of what happened in virtual time; the result is a separate record that a person, a viewer or a CI job can read. This repository ships the contract, the checks, the evaluator and a built-in fake adapter; it does not ship a virtual MCU or a physics engine.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- An SVG whose conditions are drawn as shapes with their own `id`: closed shapes for regions and keep-out areas, a circle or closed shape for a target, a line for a path. The size must be declared in `mm`, `cm` or `in` on the root, or you give a scale.
- `docsvg simtest schema` prints the JSON Schema, which is also [`schemas/simtest-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/simtest-1.0.schema.json) in the repository. It describes the contract, a trace line, the result and an adapter's capabilities.

## Bind, check, run {#quick}

<!-- tabs -->
### Command line

```bash
# Read each condition's geometry from the element it names, and record the drawing's revisions
docsvg simtest bind draft.json --svg cell.svg --output contract.json

# Refuse before running: unit, frame, calibration, a changed drawing, unsupported inputs
docsvg simtest check contract.json --svg cell.svg

# Run the built-in kinematic adapter and judge the run: trace.jsonl, result.json, overlay.svg
docsvg simtest run contract.json --svg cell.svg --output out

# Judge a trace recorded by another runner
docsvg simtest evaluate contract.json runner/trace.jsonl --svg cell.svg --output judged
```

### Rust

```rust
use document_svg::simtest::{bind, parse_contract, simulate, BindOptions, KinematicAdapter};

let svg = std::fs::read("cell.svg")?;
let draft = parse_contract(&std::fs::read_to_string("draft.json")?).map_err(|r| r.to_string())?;
let contract = bind(&draft, &svg, &BindOptions::default()).map_err(|r| format!("{r:?}"))?;
let (trace, result) = simulate(&contract, &KinematicAdapter::new(), Some(&svg));
println!("{} pass, {} fail, {} unknown", result.summary.pass, result.summary.fail, result.summary.unknown);
```
<!-- /tabs -->

`run` on the dropout fixture prints one line per expectation and the counts:

```text
Run run-a03f029c6a2f9a56: complete at 6 s virtual time (300 steps), drawing checked
pass    stops-after-dropout: the controller was in state stopped 0 s after drop (virtual time)
pass    stops-in-gap: entered sensor-gap at 1.36 s
pass    clear-of-keep-out: kept clear of keep-out for the whole run
pass    inside-cell: stayed within cell at every boundary
pass    never-arrives: the controller was never in state arrived
5 pass, 0 fail, 0 unknown
```

The exit status is 0 when the run completed and every expectation passed, 1 when any failed or is unknown or the run is partial, and 3 when the contract was refused before running. The repository's own fixtures are in `tests/fixtures/simtest/`: `cell.svg` and three drafts, `normal.json`, `dropout.json` (one position reading missing in the sensor gap, after which the firmware must stop) and `delayed.json` (position readings 0.1 s late, which a tight `follow` catches).

## The contract {#contract}

| Part | What it holds |
|---|---|
| `source` | The drawing's file name, its document revision (`sha256` of the SVG bytes) and its display revision (`rendition`, the SDK rendition id of the drawing with this converter version and the default options), written by `bind` |
| `frame` | `id`, `unit` (`mm`, `cm`, `m`, `in`), `y_axis` (`down` as in the SVG, or `up`, mirrored), `scale` (frame units per SVG user unit) and `scale_status` (`declared` by the drawing or `specified`), and the `calibration` (`id`, `version`) the conditions assume |
| `conditions` | `region`, `keep_out`, `target` and `path`, each with `source.element_id`, the `geometry` in frame units, an SDK `selector` for the same geometry in the drawing's source space, and an optional `tolerance` |
| `channels` | Sensor (and declared actuator) channels: `quantity` (`position_x`, `position_y`, `heading`), `unit`, `range`, `interface` (such as `encoder0`), `direction` and seeded `noise` |
| `scenario` | The `model` (`point` or `differential_drive`, its version and limits), the `controller` (kind, firmware name and build, the path to follow, speed, the sensors it reads, its watchdog), the `initial` state and the `events` |
| `expectations` | `reach`, `avoid`, `stay_within`, `enter`, `follow` and `state`, each with an `id` |
| `simulator` | The adapter that may run it and its version; the fake adapter's injected `faults` |
| `run` | `seed`, the virtual `clock` (`step`, `max_lag`), `limits` (`duration`, `max_steps`) and the default `tolerance` |

`bind` reads every shape through the same SVG reader as [fabrication](fabrication.md), with every transform applied. A region or keep-out element must be closed, a target is a circle's centre or a closed shape's centroid, and each element must be one subpath: an id that is missing, open where a closed shape is needed, or several subpaths is refused rather than guessed. The SDK selectors resolve on the drawing's manifest (`docsvg manifest cell.svg`), whose page records the SVG user space as its source space, so [annotation tools](annotations.md) can show the same places.

## Events, triggers and readings {#events}

An event combines one trigger with one or more actions. Triggers are checked only at the synchronisation boundaries of virtual time (every `run.clock.step` seconds):

| Trigger | Fires at |
|---|---|
| `at` | The first boundary at or after `time` |
| `enter`, `exit` | The first boundary where the model is inside the region (its edge counts as inside) after being outside, or the reverse |
| `after` | The first boundary `delay` seconds or more after another event |

Events due at the same boundary apply in ascending `priority`, then in the order the contract lists them; an `after` event made due by another at the same boundary comes after it. The order in which a host receives anything is never used. Actions are `set_sensor` (replace a reading for `samples` boundaries), `delay_response` (deliver a sensor's readings `delay` seconds late) and `observe` (record a labelled moment). A reading is `{"value": 12.5, "unit": "mm"}` or `{"missing": true}`; 0 never stands for a missing reading, a value in another unit than its channel is refused, and one outside the channel's range is refused.

## Refused before running {#refusals}

`docsvg simtest check`, `run` and the `preflight` function refuse a contract, and nothing runs, when:

| Code | Meaning |
|---|---|
| `unbound`, `invalid_contract` | Conditions without geometry, ids used twice, references to missing conditions, channels or events, numbers out of range |
| `unit_mismatch` | The frame, a channel or a reading is in a unit the adapter does not take, or a position channel is not in the frame's unit; lengths are never converted |
| `frame_mismatch`, `calibration_mismatch` | Another direction of +y, frame id or calibration version than the adapter's (or, when judging, the trace's) |
| `stale_document`, `stale_display`, `stale_geometry` | With `--svg`: the drawing is another revision, displays differently with this build, or an element now reads differently; bind again and review the conditions |
| `unsupported_adapter`, `unsupported_model`, `unsupported_controller`, `unsupported_channel`, `unsupported_trigger`, `unsupported_action`, `unsupported_clock`, `unsupported_capability` | The adapter does not declare it, such as an interface `can0`, an actuator, a host clock or fault injection |
| `out_of_range` | A reading outside its channel's range, a step shorter or a limit longer than the adapter takes |

`docsvg simtest adapters` prints what the built-in adapter declares: models, controllers, units, axes, channels with their units and interfaces, triggers, actions, clock, step and limits, and whether it is deterministic.

## The run and the trace {#run}

One coordinator owns virtual time. At each boundary it fires the due events, reads the plant's sensors (adding seeded noise, then delays, then replacements), asks the controller (the virtual MCU side) to process the readings and step to the next boundary, then the plant (the physical side) to apply the command and step. The next boundary starts only after both confirmed it. A participant that stops, times out or reports a clock further behind than `max_lag` ends the run as `partial` with a fault record naming it; a run where only one side advanced is never reported complete. Reaching `max_steps` before the scenario's duration is partial too.

The trace is JSON Lines. The first line is the header (`run_id`, the contract's id and SHA-256, the seed, the clock, the frame with its calibration, the adapter and its participants); every other line is a `sample` (the true pose, the readings the controller saw, its state and command), an `event`, a `fault` or the `end`, each stamped with `run_id`, `stream`, `epoch`, `sequence`, `step` and `t`. When a trace is judged, records are put in order by `epoch` and `sequence`, not by line; only the last epoch counts (an earlier one is a run that restarted); identical repeats are dropped and counted; a repeated sequence with other content, a field the schema does not have (such as a host time) or a `t` that is not the virtual time of its step is refused.

## The result and the overlay {#result}

`result.json` gives each expectation a verdict:

- `pass` or `fail`, with the moment (step, time, sequence, position), the measured distance or delay and its unit, the events involved, and `sources`: the condition, the SVG `element_id` and the SDK selector.
- `unknown` when the trace does not settle it, typically because the run is partial: a keep-out not entered before a fault is not a pass.

The result also records the run's status and reason, the seed, the adapter, the trace's SHA-256, the events as they fired and where, the faults, how the trace was put in order, and `measurement`: the clock is virtual, `host_time` and `hardware` are false. A delay measured in virtual time is not a worst-case execution time on hardware. `reproducibility` says what a replay needs (the same contract, seed, adapter version and docsvg build) and its limits: the point model uses only exactly rounded arithmetic, while the differential-drive model uses the platform's `sin`, `cos` and `atan2`.

With `--svg`, `overlay.svg` is the drawing embedded unchanged with a layer `docsvg-simtest` above it: each condition outlined in the colour of its worst verdict, the path the model took, where each event fired, and each assertion's evidence point, each carrying `data-condition`, `data-element-id`, `data-assertion` or `data-event`.

## Adapters {#adapters}

`SimAdapter` declares `Capabilities` and sets up two participants for a contract: a `Controller` (the firmware: readings in, a command out, step to a virtual time) and a `Plant` (a command in, step, the pose out). The built-in `KinematicAdapter` is a fake: a waypoint-following controller that stops after `watchdog_samples` missing readings, and a point or differential-drive kinematic model, with injectable `stop`, `timeout` and `lag` faults to test how runs that do not complete are recorded.

An adapter for a virtual MCU such as Renode would implement `Controller` through its External Control API (write each channel's reading to the peripheral its `interface` names, advance the machine to the boundary, read the actuators back), and an adapter for a physics engine would implement `Plant`. Neither ships here, and neither was verified: the contract, the coordinator's order and the checks are what this repository tests. AI agents get `check`, `run` and `evaluate` as the read-only `simtest` tool of `docsvg mcp`.

## Pitfalls {#pitfalls}

> [!WARNING]
> The built-in kinematic adapter is not a simulation of your machine. A pass says the contract, the conditions and the judgement fit together; it says nothing about firmware timing or physics.

> [!WARNING]
> A drawing in `px`, `pt` or without units has no physical size. Give `--scale` to `bind`; a size is never guessed, and a changed drawing makes the contract stale until it is bound again.

> [!WARNING]
> Virtual time is not host time or hardware time. Keep measurements from hardware in a separate result; a trace with host times in it is refused.

> [!WARNING]
> Elements need their own `id`, one subpath each. Grouped or combined paths are refused instead of being split by guesswork.

## Related pages {#related}

- [Fabrication](fabrication.md): the same SVG reader, units and scale rules.
- [Anchors and annotations](annotations.md): manifests, selectors and coordinate spaces on converted drawings.
- [SVG for AI prompts](ai.md): the MCP server and its other tools.
- [Capabilities](capabilities.md): what each runtime offers.
