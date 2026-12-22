# Work plans: SVG to drawing and capture

`docsvg work` turns the lines, shapes and curves of an SVG into a work plan for a calibrated two-axis machine: a pen plotter, a drawing robot, or a camera stage that captures pictures at points. Before anything is written, it checks the plan against the machine as it is now. It can then simulate the plan, write it as G-code and resume a run without doing anything twice.

The plan (a MotionRecipe) has three kinds of operation: `tracePath` (pen down along a path), `moveWithoutDrawing` (pen up) and `captureAtPoint`. Every operation records the element and segment of the SVG it came from, the tool state, the speed limits, its pre- and post-conditions and a digest of its input. The plan is the physical-work payload of an [inspection recipe](inspection-recipes.md), not a workflow of its own: a job can name the recipe, its revision and its run.

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- An SVG of lines, rectangles, circles, ellipses, polylines, polygons and paths. Text and pictures are refused, or listed as skipped when you ask for that; convert text to paths first.
- A machine profile (JSON): the machine's unit, axis ranges, speeds and accelerations, its tools, and a calibration of the work surface measured on the machine.
- A job (JSON): the work surface, where the drawing goes on it, the pen, the flattening tolerance and the order.
- No machine is needed: the simulation adapter stands in for one.

## Plan, check, simulate and write G-code {#quick}

```bash
docsvg work validate --job job.json --profile plotter.json
docsvg work plan drawing.svg --job job.json --profile plotter.json --output plan.json
docsvg work check plan.json --profile plotter.json --svg drawing.svg --adapter gcode
docsvg work simulate plan.json --profile plotter.json --svg drawing.svg \
  --run run.json --journal machine.json --trace trace.json --overlay overlay.svg
docsvg work gcode plan.json --profile plotter.json --svg drawing.svg --output plan.nc
```

`plan` prints the status, the counts, the lengths, the largest flattening error and everything it left out:

```text
plan-9a80534512e4 planned
  17 operation(s): 7 trace(s) (4 closed), 9 move(s), 1 capture(s); 160 point(s)
  drawing 845.231338 mm, travel 558.056751 mm (662.510262 mm in drawing order); largest flattening deviation 0.047259 mm
  skipped svg-circle-9#0 (capture_marker): marks a capture point; photographed, not traced
  skipped svg-line-8#0 (duplicate): traces the same line as svg-line-1#0 within 0.05 mm
```

The exit status is 0 for valid, planned, ready, completed or written, 1 for invalid, blocked, refused, uncertain or unfinished, and 2 when a file could not be read. `validate` and `plan` print JSON with `--json`; the other commands write their records to the files you name.

A machine profile and a job look like this (the full fixtures are in `tests/fixtures/work/`):

```json
{
  "schemaVersion": "1.0", "kind": "document-svg/machine-profile",
  "machineId": "plotter-a3", "revision": 3, "kinematics": "cartesian-2axis", "unit": "mm",
  "axes": {"x": {"min": 0, "max": 430, "maxSpeed": 200, "maxAcceleration": 1500},
           "y": {"min": 0, "max": 310, "maxSpeed": 150, "maxAcceleration": 1000}},
  "tools": [{"toolId": "pen-black", "kind": "pen", "drawSpeed": 40, "travelSpeed": 120, "settleMs": 150,
             "gcode": {"down": ["M3 S30", "G4 P0.15"], "up": ["M3 S90", "G4 P0.15"]}}],
  "calibration": {"revision": "cal-2026-12-01", "surfaceId": "desk-a3", "unit": "mm", "maxResidual": 0.2,
                  "points": [{"surface": [0, 0], "machine": [5, 302]},
                             {"surface": [400, 0], "machine": [405, 302]},
                             {"surface": [0, 280], "machine": [5, 22]}]}
}
```

```json
{
  "schemaVersion": "1.0", "kind": "document-svg/work-job",
  "confirmation": {"status": "confirmed"},
  "surface": {"surfaceId": "desk-a3", "unit": "mm", "width": 420, "height": 297},
  "placement": {"method": "declared", "origin": [20, 20]},
  "toolId": "pen-black",
  "flattening": {"tolerance": 0.05, "maxPointsPerOperation": 5000, "maxPoints": 100000},
  "order": "nearest",
  "expect": {"calibrationRevision": "cal-2026-12-01"}
}
```

AI agents can plan with the `plan_work` tool of `docsvg mcp`. It is read-only: it plans and checks, and it neither sends nor writes. Rust programs use `document_svg::work_ir`:

```rust
use std::path::Path;
use document_svg::work_ir::{self, ExecuteOptions, SimulationAdapter, WorkDocument};

let document = WorkDocument::open(Path::new("drawing.svg"), None)?;
let plan = work_ir::plan(&document, &job, &profile);
let mut machine = SimulationAdapter::new(&profile, &plan, None);
let report = work_ir::execute(&plan, &profile, None, &mut machine, &ExecuteOptions::default())?;
let trace = machine.trace(&report.run_id, &plan);
```

## From SVG to the machine {#frames}

Coordinates go through three frames, and the plan stores each matrix in `frames`:

1. **SVG user units** (y down), after every `transform` and the root `viewBox`.
2. **The work surface** (origin at its top-left corner, y down, in the job's `surface.unit`). The job's `placement` says how the drawing lands on it:
   - `declared` uses the size the SVG root declares in `mm`, `cm` or `in`.
   - `scale` gives `unitsPerUserUnit`, an `origin` and a `rotation` in degrees.
   - `points` gives pairs of measured points: two points fit a similarity, three or more an affine map. A fit whose residual is over `maxResidual` is refused.
3. **The machine**, through the profile's `calibration`: pairs of surface and machine points with the same fits and a residual check. With two points, `machineYAxis` (`up` by default) says which way the machine's y points.

The surface unit, the calibration unit and the profile unit must be the same physical unit (`mm`, `cm`, `m` or `in`). An SVG without a physical size (`px`, `pt` or no unit) is never read as millimetres. `declared` is refused with `unit_not_physical`, and you give a `scale` or measured `points` instead.

## What the plan holds {#plan}

- **Flattening.** Curves are flattened in machine units, so `tolerance` is a physical distance. The number of segments comes from a bound on the curve's second derivative. The largest distance between the curve and its segments is measured and recorded per operation and in the summary. A curve that needs more than `maxPointsPerOperation`, or a plan over `maxPoints`, is refused (`too_many_points`): it is never thinned to fit.
- **Closed contours, duplicates and moves.** A closed shape, or a path that ends on its start, is a trace with `closed: true` and `closure` set to `explicit` or `coincident`. A trace that repeats another (in either direction) is listed in `skipped` with `duplicate` and `duplicateOf`. Use `"duplicates": "keep"` to draw it again. A `moveWithoutDrawing` comes before every trace and capture.
- **Drawing order and work order.** `ordering.drawOrder` lists the traces and captures in document order. The operations run in work order. With `"order": "nearest"` the work order goes to the nearest next start and may reverse an open path (`reversed: true`). The plan records the travel of both orders.
- **Ids.** `operationId` is derived from the element and the segment, so it stays the same from the plan through the run, the journal, the trace and the G-code comments. `source.elementId` is the id that `docsvg manifest` and the [annotation](annotations.md) tools use (`svg-line-1`, `svg-poly-3`). It is left out when the element index has no element for it: ellipses, and paths that the index splits differently. `svgId`, `tag` and `ordinal` still name the element. `inputDigest` covers the tool, the speed, the path and the conditions.
- **Captures.** The job's `capture.elements` (element ids, or `#` and the SVG id) become `captureAtPoint` at the centre of each element's box, with the camera tool. The marker shapes are not drawn; they are listed as `capture_marker`.

Everything the plan leaves out is listed in `skipped` with a reason: `duplicate`, `unsupported_element`, `not_rendered` (inside `defs`, `clipPath`, `mask`, `symbol`, `marker` or `pattern`), `hidden` or `degenerate`.

## What is refused before any output {#checks}

A plan that fails a check has status `blocked` (or `invalid` for a malformed job or profile), no operations, and one reason per problem:

| Code | Meaning |
|---|---|
| `unit_not_physical`, `unit_mismatch` | A size in px or pt, or the surface, calibration and profile in different units |
| `untransformable`, `calibration_residual` | The points do not fit a map, or fit it worse than `maxResidual` |
| `calibration_missing`, `calibration_mismatch`, `stale_calibration` | No calibration, one for another surface, or not the revision the job expects |
| `stale_display`, `stale_source`, `machine_mismatch` | The drawing shown, the source file or the machine is not the one the job expects |
| `unsupported_tool`, `unsupported_kinematics`, `unsupported_element` | A tool the profile or adapter lacks, a machine that is not two-axis Cartesian, or text, pictures and `use` |
| `out_of_range`, `capture_target_missing`, `too_many_points` | Targets off the surface or out of the axis range, a capture without its element, or too many points |

`check`, `simulate` and `gcode` check again against the profile they are given. A changed machine, calibration, profile revision or unit, a display revision other than the one passed with `--display-revision`, a tool the adapter cannot drive, or a target out of range stops the command before it writes anything. A `draft` job runs only in the simulation unless `--allow-draft` is given. A `deprecated` job does not run.

## Runs, resuming and uncertain operations {#runs}

A run is identified by `runId`, which by default is derived from the plan and the adapter. Each operation in the run is `pending`, `sent`, `completed`, `uncertain` or `failed`. A send is keyed by the run id, the operation id and the input digest:

- A completed operation is never sent again. Running the same command again sends only what is left (`--max-operations` stops early on purpose).
- The same run and operation id with another digest is a conflict (`run_conflict`), found from the run record or, without it, from the machine's journal.
- An operation whose result was lost becomes `uncertain`. The run blocks, and `simulate` and `gcode` refuse it (`uncertain_operations`) until `docsvg work reconcile` settles it from the machine's journal (`--journal`) or from an observation (`--evidence`). An uncertain operation is never resent and never taken as done on its own.
- A G-code program cannot report back, so everything it writes is `sent`. Reconcile what the controller says it ran before writing the rest.

## The simulation and the overlay {#simulate}

The simulation adapter is a two-axis machine with per-axis speed and acceleration limits and trapezoidal moves. It keeps a journal (`--journal`) the way a controller would. `--lose-result OP` and `--drop OP` simulate a lost answer and a lost send.

The trace records each operation in machine coordinates with times, and in page points, with the element id and segment. `compare` measures how far each traced path is from the exact SVG geometry (`comparisons` in the trace). The overlay draws the page with traces in blue, moves as grey dashes, captures in orange and uncertain operations in red. Each mark carries `data-operation-id`, `data-element-id` and `data-segment`. A resumed run adds to the trace of the same run.

## G-code from the profile {#gcode}

`docsvg work gcode` writes the machine profile's own program:

- the unit is `G21` or `G20`, from the profile;
- the feed is `F` from the operation's speed;
- the pen moves use the tool's `down` and `up` lines and the camera uses its `capture` lines;
- the program starts with the profile's `start` lines and ends with its `end` lines;
- each operation is preceded by a `(op …)` comment with its id, source and digest.

A tool without the lines it needs is refused rather than given made-up ones.

`docsvg reverse --format gcode` is the older, fixed export. It always writes millimetres from SVG user units, with fixed feeds and `M03 S1000`/`M05`, and it knows no calibration, tools or runs. It is unchanged, so are the G-code reader and its fixtures.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Simulated, not verified on a machine.** The plan is checked against the profile and the simulation; the real controller plans its own acceleration and may differ. Run a dry pass above the surface first.

> [!WARNING]
> **A calibration is a measurement.** When the surface or machine moves, measure again and give the calibration a new `revision`. A plan for the old revision is then refused, as it should be.

> [!WARNING]
> **Strokes, not fills.** The centreline of each element is traced. Stroke width, fill, dash patterns, markers and text are not drawn.

> [!WARNING]
> **Ellipses and some paths have no element id.** The element index has no element for an ellipse, and none for a path it splits differently. These operations name the SVG id, tag and position instead.

## Related pages {#related}

- [Draw only the missing lines again](redraw.md): a photograph of the sheet compared with the plan.
- [Inspection recipes](inspection-recipes.md): The recipe contract this plan is the physical-work payload of.
- [Anchors and annotations](annotations.md): The element ids and overlays the plan refers to.
- [Fabrication](fabrication.md): Plates with through holes from SVG outlines, in real units.
- [SVG for AI prompts](ai.md#assistants): The `docsvg mcp` tools, including `plan_work`.
- [Capabilities](capabilities.md): `work_plan` in the capability table.
