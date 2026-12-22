# Failure hypotheses

`docsvg failure` takes a model's hypotheses about why a recorded robot run failed, tries each in simulation, and lays the ones that reproduce the failure beside the recording at the same seconds.

A model that watches a failed run can say what might have gone wrong: the shelves stood closer, the encoder stopped answering, the floor was wet. Those are guesses. Here each guess has to name a variable of a [counterexample specification](counterexample.md), which is then changed and run. What the specification has no variable for is kept as `inexpressible`. The report says what reproduces the failure and never what caused it. docsvg calls no model, sends nothing and commands no robot.

## Before you begin {#before}

- A [counterexample specification](counterexample.md) of the scene, whose unchanged scene passes the expectations the recorded run did not meet.
- The frames the model watched, in the folders [`docsvg robotlog read`](robotlog.md) wrote.

```bash
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 9 --end 13 --fps 4 --output reads/1
```

For an ordinary video, take the frames out with another tool and put `frames.json` beside them:

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 11.0, "file": "f44.png"}]}
```

## Tell the model what it may name {#context}

```bash
docsvg failure context aisle.json --read reads/1 --output context.json
```

`context.json` holds the instructions, the variables with their unit, base value and range, the expectations, what the simulation leaves out, the seconds of the frames, and `answer_schema`. The schema only takes the variables and expectations of this specification. Add `--trace index.json` for the operations of a [firmware trace](firmware-trace.md) of the same drawing. Send the model the frames, the drawing and this file.

Each hypothesis of the answer is one condition:

```json
{"id": "dropout", "text": "The encoder stopped answering.",
 "variable": "x-dropout", "value": 5,
 "evidence": [{"frame_seconds": 11.0, "trace_id": null, "text": "It stands still."}],
 "confidence": null}
```

When the condition has no variable, `variable` and `value` are null. When the value cannot be told, only `value` is null, and the levels of the specification are tried.

## Try the hypotheses {#test}

```bash
docsvg failure test aisle.json --hypotheses answer.json --read reads/1 \
  --start 9.4 --map maps/aisle --output report
```

```text
reproduced dropout (failure_reproduced): at x-dropout = 5 samples the run fails reaches-goal and never-stops
  reaches-goal fails at 3 samples and holds at 2
  never-stops fails at 3 samples and holds at 2
  14 pair(s) of frames: report/hypotheses/dropout/comparison/side-by-side.svg
inexpressible slip (no_variable): no variable of the specification stands for this condition
not_reproduced gap (failure_absent): none of the 5 value(s) of aisle-gap tried makes the run fail reaches-goal and never-stops
1 reproduced, 1 not, 1 inexpressible, 0 untested. A reproduction is not the cause; a person decides.
```

| Outcome | What it means |
|---|---|
| `reproduced` | With only this variable changed, a run fails every expectation the recording fails |
| `not_reproduced` | Runs were judged and none does. `failure_partly` when some of the expectations fail, but not together |
| `inexpressible` | `no_variable`, `unknown_variable`, `outside_range`, `not_integer` or `base_value`. Nothing was run, and the value was not moved into the range |
| `untested` | No case could be judged, for example because every one breaks a placement constraint |

A value is tried with up to two values on either side of it, a twentieth of the range apart, and never past the base value. The report says between which two values each expectation begins to fail. `--expectation ID` replaces the model's reading of what the run did not meet with yours.

The answer is refused with exit status 3, before anything is run, when it is about another specification or recording, names an expectation the contract does not have, or when the unchanged scene already fails.

## Compare with the recording {#compare}

Each reproduced hypothesis gets a `comparison` folder. `side-by-side.svg` shows the recorded frame on the left and the simulated one of the same second on the right, at most 24 pairs, those nearest the failure. `scene.svg` and `motion.json` are the simulated run as a [motion video](video-read.md).

| Option | What it adds |
|---|---|
| `--start SECONDS` | The second of the recording the run starts at. The report then says how much later or earlier the recorded failure comes. Without it the two failures are laid on each other |
| `--map DIR` | The folder [`docsvg spatial map`](spatial.md) wrote for this drawing. Each pair then has the distance between the recorded and the simulated position |

A model can be shown the pairs and asked what differs. Its answer is kept with the measured distance, for a person's review:

```bash
docsvg failure schema --differences > differences.schema.json
docsvg failure differences report --differences differences.json --output gaps.json
```

A difference about a pair that does not exist is dropped with the reason, and the exit status is 1.

## Read the report {#report}

| File | What it is |
|---|---|
| `report.json`, `report.md` | Every hypothesis with its outcome, evidence, cases and comparison |
| `overlay.svg` | The simulated paths and, with `--map`, the recorded one over the drawing |
| `annotations.json` | Each hypothesis as an [annotation](annotations.md) that needs review. [`docsvg annotate compare`](model-comparison.md) lines up those of several models |
| `hypotheses/ID/dataset/` | The specification made from the hypothesis and its runs, which `docsvg counterexample replay` checks again |
| `frames/` | The recorded frames that are cited or compared |

Evidence is looked up again: `not_shown` means no returned frame has that second, `not_in_trace` that the index has no such entry. The hypothesis is still tried. The schemas are `schemas/failure-*-1.0.schema.json`.

## From Rust {#api}

```rust
use document_svg::failure::{Outcome, Recording, Setting, test};

let recording = Recording::open(&["reads/1"], None)?;
let examination = test(&Setting { spec: &spec, recording: &recording, /* … */ }, &answer)?;
for one in &examination.report.hypotheses {
    println!("{}: {}", one.id, one.outcome.name());
}
```

`Setting` also takes another `SimAdapter`. There is no MCP tool.

## What is not verified {#unverified}

This was checked with a synthetic failure and made-up answers, without a real recording, robot or model:

- Whether a model can name the right variable from a recording.
- Whether frames side by side help when a camera picture and a drawing look so different.
- Any adapter but the built-in kinematic one, which has no contact, friction or load.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A reproduction is not the cause.** Sensor dropout and a blocked wheel can both stop a robot in the same place. Look for what tells them apart before you change anything.

> [!WARNING]
> **Not reproduced is not ruled out.** Only a few values were run, on a model that leaves much out.

> [!WARNING]
> **Failures laid on each other hide the timing.** Give `--start` when you know when the run began.

> [!WARNING]
> **`inexpressible` is a gap in the specification.** When several hypotheses name the same missing condition, add a variable for it, or a simulator that has it.

## Related pages {#related}

- [Counterexamples from a drawing](counterexample.md): the variables and the runs.
- [Robot recordings on the floor plan](robotlog.md): the frames and the positions.
- [Comparing models' annotations](model-comparison.md): hypotheses of several models side by side.
- [Command line](cli.md): every `docsvg` command.
