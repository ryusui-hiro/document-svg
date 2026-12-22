# Counterexamples from a drawing

`docsvg counterexample` varies a scene drawn in an SVG one condition at a time — shelf spacing, where an object stands, the start pose, sensor dropout, noise and delay, speed — runs every case through a [simulation test contract](simtest.md), and writes a reproducible dataset that says which change makes which expectation fail, with each case drawn back over the drawing.

The specification keeps apart the base scene (the drawing, the simtest contract made from it and the frame its numbers are in), the variation space (a few declarative parameters, no script), the constraints a generated scene must meet, cases proposed by a model or a person, and the search that shrinks a failure. The dataset keeps apart scenes that could not be made (`invalid`), scenes left out on purpose (`excluded`), runs that stopped early (`incomplete`), and runs that passed or failed. Only the fake kinematic adapter of `docsvg simtest` runs here: no physics engine, robot policy or robot is connected.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- A drawing and a `docsvg simtest` contract made from it (a draft is bound on the way; a bound one is checked against the drawing). See [Simulation tests](simtest.md).
- `docsvg counterexample schema` prints the JSON Schema, which is also [`schemas/counterexample-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/counterexample-1.0.schema.json) in the repository. It describes the specification, a case, the manifest and a replay report.

## Check, generate, replay {#quick}

<!-- tabs -->
### Command line

```bash
# Refuse before generating: unit, frame, calibration, stale drawing or contract, missing assets
docsvg counterexample check aisle.json

# Generate, run and judge every case, shrink the failures, write the dataset
docsvg counterexample generate aisle.json --output dataset

# Read it back: check every hash, make each contract again, judge the recorded traces again
docsvg counterexample replay dataset --svg warehouse.svg

# Judge traces another runner wrote, one CASE-ID.jsonl per case
docsvg counterexample replay dataset --traces runner-traces
```

### Rust

```rust
use document_svg::counterexample::{generate, parse_spec, Inputs};
use document_svg::simtest::KinematicAdapter;

let spec = parse_spec(&std::fs::read_to_string("aisle.json")?).map_err(|r| r.to_string())?;
let inputs = Inputs {
    drawing: std::fs::read("warehouse.svg")?,
    contract: std::fs::read("warehouse.json")?,
    assets: Default::default(),
};
let dataset = generate(&spec, &inputs, &KinematicAdapter::new()).map_err(|r| format!("{r:?}"))?;
println!("{} cases, {} fail", dataset.manifest.summary.total, dataset.manifest.summary.fail);
```
<!-- /tabs -->

`generate` on the repository's fixture (`tests/fixtures/counterexample/`: a warehouse aisle between two shelves with a pallet, and `aisle.json`) prints the counts and, for each falsified expectation, the shrunk case and its boundary:

```text
20 cases: 9 pass, 9 fail, 2 invalid, 0 excluded, 0 incomplete (18 ran); 3 shrunk
falsified reaches-goal: 3 case(s) varying x-dropout, speed; minimal case-0020: x-dropout fails at 3 samples (holds at 2)
falsified clear-of-shelf-b: 4 case(s) varying aisle-gap, pallet-y; minimal case-0021: aisle-gap fails at 20 mm (holds at 20.5)
falsified clear-of-pallet: 2 case(s) varying pallet-y; minimal case-0022: pallet-y fails at 2 mm (holds at 1.75)
falsified never-stops: 2 case(s) varying x-dropout; minimal case-0020: x-dropout fails at 3 samples (holds at 2)
```

The exit status of `generate` is 0 when the dataset was written (failing cases are its point) and 3 when the specification was refused; `replay` gives 0 when everything matched, 1 when a result or verdict differs, 3 when a file or the drawing changed.

## The specification {#spec}

| Part | What it holds |
|---|---|
| `scene` | The `drawing` and the base `contract` by path (relative to the specification) with an optional `sha256` pin, the `frame` its numbers are in (`id`, `unit`, `y_axis`, `calibration`), a `scale` for a drawing without a physical size, and other `assets` (such as a robot profile) by id, path and hash |
| `generator` | `strategy` (`one_at_a_time`, `grid` or `random`), `seed`, `count` for random, `max_cases` |
| `parameters` | What varies, each with an `id`, `kind`, `range`, `levels` or `steps`, an optional `resolution` and the `unit` its values are in |
| `constraints` | `inside` (a condition lies in a region) and `clear` (a condition keeps `min` from another), each making a violating scene `invalid` or, with `"on_violation": "exclude"`, `excluded` |
| `proposals` | Cases proposed by a model (`ai`) or a `person`, with who proposed them; the proposed values are kept apart from the adopted ones |
| `physics` | Physical properties asked for; the simtest adapters model none, so a `required` one refuses the specification and an optional one is listed as omitted |
| `search` | Whether to shrink failures, `max_trials`, `max_steps` and which expectations |

| Kind | Varies | Unit |
|---|---|---|
| `translate` | A region, keep-out area or target along `axis` | frame unit |
| `gap` | The space between `from` and `condition` along `axis`, by moving `condition` (shelf spacing) | frame unit |
| `initial_offset` | The start position along `axis` | frame unit |
| `sensor_dropout` | Missing readings of `channel` for that many samples from `at` | `samples` |
| `sensor_noise` | The noise deviation of `channel` | the channel's unit |
| `sensor_delay` | Readings of `channel` that many seconds late from `at` | `s` |
| `controller_speed` | The controller's cruising speed | frame unit per second |
| `run_seed` | The run's seed | `1` |

Every case starts from the base case, in which every parameter is at its base value and the contract is the base contract byte for byte. A parameter at its base value changes nothing. No kind changes only how the scene looks: every parameter is geometry, sensing, timing or a seed, and the case says which.

## Refused before generating {#refusals}

| Code | Meaning |
|---|---|
| `unit_mismatch`, `frame_mismatch`, `calibration_mismatch` | The specification's frame, or a parameter's unit, is not the base contract's; numbers are never converted |
| `stale_document`, `stale_display`, `stale_geometry`, `stale_contract`, `stale_asset` | The drawing, the base contract or an asset is not the revision pinned or bound |
| `missing_asset` | An asset named by the specification is not there; it is not replaced by a default |
| `unsupported_parameter`, `unsupported_property` | A kind the generator does not vary (such as `friction`), a path moved as if it were the scene, a required physical property the adapter does not model |
| `missing_condition`, `missing_channel`, `invalid_spec`, `too_many_cases` | References, ranges, levels and ids that do not fit, and more cases than `max_cases` |

The base contract must also pass the adapter's preflight, so every refusal of [`docsvg simtest check`](simtest.md#refusals) applies.

## Cases and outcomes {#cases}

Before a case runs, its scene is checked: the constraints, a start position or a `reach` target inside a keep-out area (the task is impossible by construction, so the scene is `invalid`, not a failure of the controller), a proposed value outside its range or not a whole number (kept as `proposed`, not adopted, never clamped), and the adapter's preflight. Each line of `cases.jsonl` then records:

- `values`: per parameter the `base`, `adopted` and `proposed` values, its unit and effect, and whether it `varied`; `fixed` lists the parameters held at their base value;
- `changes`: every difference from the base contract as a JSON Pointer with `from` and `to`, and `provenance`: the condition, channel or field each parameter acts on, with the SVG `element_id` and SDK selector;
- `expected` (`pass`: every expectation of the base contract is expected to hold) and `status`: `pass`, `fail`, `invalid`, `excluded` or `incomplete` (stopped early or an expectation left unknown), with the `violations`;
- `run`: `origin` `run`, the run id, where the model stopped and in which controller state, the trace and result hashes; `assertions` with their verdicts and the elements they point at; `falsified`: the expectations it shows can fail.

`manifest.json` counts every generated and proposed case once (`pass + fail + invalid + excluded + incomplete = total`), per expectation too, with the cases that did not run as `not_run`; nothing drops out of the denominator. Shrunk cases are listed in `cases.jsonl` but counted apart. The manifest also records the generator (name, version, build, strategy, seed), the scene's hashes, the environment (adapter and participants, the policy under test, what the physical model models and what it omits, the initial pose, the clock, the output formats, the assets, and how outcomes are judged: by the contract's expectations on the trace, `visual_similarity` false), the resolved parameters, the falsifications and the SHA-256 of every file.

## The search {#search}

After the sweep, the first failing case of each falsified expectation is shrunk towards the base scene: each varied parameter is first set back to its base value, and if the failure goes with it, bisected on its grid between the base and the failing value. The shrunk case records where the expectation still `failing` and the nearest value where it did not fail (`passing`), the parameters it could reset, and the runs it took. Bisection assumes the expectation changes once between the two values; the boundary is the one found on the grid, not proven unique. Two expectations that shrink to the same scene share one case.

## Overlays {#overlays}

`cases/CASE/overlay.svg` is the [simtest overlay](simtest.md#result) of the case's contract and run — the drawing embedded unchanged, conditions where the case put them in the colour of their verdict, the path taken, where each expectation was judged — with a layer `docsvg-counterexample` above it: each moved condition's base outline and an arrow to where it went (`data-base-of`, `data-element-id`, `data-parameter`), a moved start, the stop position (`data-stop`, `data-final-state`) and a caption with the case's status, values and violations. An invalid case is drawn too, with its violations. `overlay.svg` is the base case with every run's stop position in the colour of its status and the counts and boundaries as text.

## Replay and new runs {#replay}

`replay` never runs anything. It checks every file against the manifest (`missing_file`, `stale_file`) and the drawing against the recorded revision (`stale_document`), makes each case's contract again from `base.contract.json` and its adopted values and compares its hash and changes, then judges the recorded trace again (`origin` `replay`, result bytes compared) or, with `--traces`, the trace another runner wrote for the case (`origin` `external`, verdicts compared). A new run of a changed policy or adapter is a new dataset with its own manifest. The kinematic adapter is deterministic; an adapter with a physics solver or a GPU may not give bit-identical traces, and that was not verified.

## Pitfalls {#pitfalls}

> [!WARNING]
> A pass or a boundary here is about the fake kinematic adapter, which does not collide, slip or carry mass. It shows which drawn condition an expectation is sensitive to; it is not evidence that a robot succeeds.

> [!WARNING]
> Numbers in the specification are in the base contract's frame. A specification in other units, another frame or calibration is refused; convert it yourself and say so.

> [!WARNING]
> Model proposals are only proposals. A value outside its parameter's range is kept as proposed and the case is invalid; it is never clamped into a valid scene.

> [!WARNING]
> Counts include invalid, excluded and incomplete cases. Quote the whole summary, not the pass rate of the cases that ran.

## Related pages {#related}

- [Make labelled pictures for a robot from a drawing](labelled-images.md): scenes, masks and inspected pictures for training.
- [Failure hypotheses](failure-hypotheses.md): a model's guesses about a recorded failure, tried with these variables.
- [Simulation tests](simtest.md): the contract, the adapter and the expectations every case is judged by.
- [Floor plans to robot maps](spatial.md): calibrated drawings, frames and units.
- [SVG for AI prompts](ai.md): the read-only `counterexample` tool of the MCP server.
- [Features at a glance](capabilities.md): what each runtime offers.
