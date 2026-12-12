# Kernel quality and cost

`docsvg kernel-eval` runs small geometry kernels (curve flattening, simplification, path data compaction, rendering) on SVG cases over a sweep of their parameters, judges each output against an independent reference, counts what each run cost, and draws the trade-off as a table and a Pareto front. A candidate kernel is compared with a baseline on the same cases, quality first: one that is cheaper only because its output got worse is rejected.

The costs docsvg counts are deterministic: points and segments in and out, bytes, pixels, and for instrumented kernels abstract instructions and allocations. They are not cycles or time on any CPU. Numbers measured on hardware, in an emulator or estimated by a static analyser such as llvm-mca are imported from a trace you write, kept apart by kind, and never measured or verified by docsvg.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- SVG cases whose root declares its size in `mm`, `cm` or `in`, or a scale for each case in the plan. A size is never guessed.
- `docsvg kernel-eval schema` prints the JSON Schema, also [`schemas/kernel-eval-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/kernel-eval-1.0.schema.json) in the repository. It describes the plan, the report, the comparison and both lines of a measurement trace.

## Run a plan {#quick}

<!-- tabs -->
### Command line

```bash
# The built-in kernels and their parameters
docsvg kernel-eval kernels

# Every kernel at every parameter point on every case: report.json and pareto.svg
docsvg kernel-eval run plan.json --output out

# Attach numbers measured elsewhere (JSON Lines), refusing another build or revision
docsvg kernel-eval import out/report.json trace.jsonl --output out/measured.json

# A candidate against a baseline, quality first (exit status 1 when rejected)
docsvg kernel-eval compare out/report.json --base-kernel flatten.uniform@1 --candidate-kernel flatten.adaptive@1
```

### Rust

```rust
use document_svg::kernel_eval::{chart, compare, evaluate, to_json};

let plan = std::fs::read_to_string("plan.json")?;
let report = evaluate(&plan, std::path::Path::new(".")).map_err(|r| format!("{r:?}"))?;
std::fs::write("report.json", to_json(&report))?;
std::fs::write("pareto.svg", chart(&report))?;
let verdict = compare(&report, &report, Some("flatten.uniform@1"), Some("flatten.adaptive@1"))
    .map_err(|r| format!("{r:?}"))?;
println!("{}: {}", verdict.status, verdict.reasons.join("; "));
```
<!-- /tabs -->

`run` on the repository's fixture plan prints one line per row and the fronts. On the dense case:

```text
row                                          status  accept  hausdorff_mm  area_err  iou       topo  points  ops    ...
flatten.adaptive@1/dense/tolerance=0.02      ok      pass    0.016324      0.000284  0.999094  0     576     18088
flatten.adaptive@1/dense/tolerance=0.05      ok      pass    0.039532      0.000713  0.997803  0     368     11848
flatten.adaptive@1/dense/tolerance=0.2       ok      fail    0.183673      0.002191  0.992165  0     188     6448
flatten.uniform@1/dense/steps=8              ok      fail    0.063195      0.000544  0.995082  0     228     8992
flatten.uniform@1/dense/steps=16             ok      pass    0.024902      0.000130  0.998615  0     452     17952
front flatten / dense: flatten.uniform@1/dense/steps=2, …, flatten.adaptive@1/dense/tolerance=0.005
  recommended: flatten.adaptive@1/dense/tolerance=0.05
```

The exit status is 0 on success, 1 when `compare` rejects the candidate and 3 when a plan, trace or comparison is refused; nothing is then run, imported or ranked. The fixtures are in `tests/fixtures/kernel-eval/`: a small circle, a boundary case (a shallow curve, a sliver thinner than the coarser settings and a degenerate curve), a dense case of tight waves, a case whose coordinates overflow to non-finite numbers, and two made-up traces that exercise the importer.

## The plan {#plan}

| Part | What it holds |
|---|---|
| `unit` | `mm`, `cm`, `m` or `in`. Every length of the plan and the report is in it; a length in another unit is refused, never converted |
| `reference` | `flatten_tolerance`, the accuracy of the reference geometry, and `raster_pitch`, the pixel edge of the reference raster |
| `cases` | `id`, `purpose`, the SVG (`svg`, a file beside the plan, or `svg_inline`), its `sha256` (the document revision), the `elements` to evaluate (every path when left out; a path without an id is `#N`) and a `scale` when the drawing declares no physical size |
| `kernels` | `id`, `version`, an optional `expected_build`, and a `sweep` of values for each parameter (`tolerance`, `steps`, `epsilon`, `precision`, `pitch`) with its unit |
| `acceptance` | `max_hausdorff`, `max_area_error_ratio`, `max_length_error_ratio`, `min_raster_iou`, `max_topology_changes` |
| `objectives` | The quality metric and cost metric of each family's front, when the default does not suit |
| `measurement` | `min_samples` an imported row needs, and `outlier_mad`, how far from the median a sample is listed as an outlier |

## Kernels {#kernels}

The built-in kernels call code docsvg already runs:

| Kernel | Code | Parameter | Counters |
|---|---|---|---|
| `flatten.adaptive` | The fabrication reader's flattening (`src/fabrication/extract.rs`) | `tolerance` | instrumented twin |
| `flatten.uniform` | The SVG reader's fixed-step Bézier samplers (`src/svg/geometry.rs`) | `steps` | instrumented twin |
| `flatten.work_ir` | The work IR's flattening to a physical tolerance (`src/work_ir/geometry.rs`) | `tolerance` | inputs and outputs |
| `simplify.rdp` | The raster tracer's Douglas-Peucker simplification (`src/vectorize/contour.rs`), on each closed subpath's reference polyline | `epsilon` | instrumented twin |
| `compact.path_data` | The SVG writer's path data compaction (`src/svg/compact.rs`), read back and flattened to be judged | `precision` | inputs and outputs |
| `raster.resvg` | The renderer, at a pixel pitch, against its own render at the reference pitch | `pitch` | inputs and outputs |

Kernels of one family solve the same task and share a front. Another kernel plugs in through the `Kernel` trait in Rust (`evaluate_with` takes the list), and gets the same cases and the same reference.

## Quality {#quality}

The reference is not any of the kernels: each Bézier is split in halves until its control points lie within `reference.flatten_tolerance` of the chord, so the curve stays within that distance of the reference polyline. Each row records, per element and in total:

- `hausdorff`: the largest distance between output and reference in either direction, in the plan's unit, and the element where it occurs; `max_deviation`, from the output's vertices alone;
- `area_error_ratio` of closed subpaths and `length_error_ratio`;
- `topology_changes` with a note for each: a ring that collapsed, flipped its orientation or crosses itself where the reference does not, a subpath lost or added;
- `raster_iou`, the closed outputs and the reference filled (nonzero) on a grid of `raster_pitch`; for `raster.resvg`, the IoU against the reference render;
- `non_finite` coordinates, and `resolution`, the smallest distance the reference resolves.

A value that was not measured is `null`, never 0. Each row is `pass`, `fail` or `unknown` against `acceptance`, with the failed limits listed; a row passes only if every element does, so one bad element is not averaged away.

## Cost {#cost}

| Counter | Meaning |
|---|---|
| `points_in`, `segments_in`, `points_out`, `segments_out`, `bytes_in`, `bytes_out`, `pixels` | What went in and came out |
| `ops` | Abstract instructions by kind (add, mul, div, sqrt, trig, cmp, conv, store), each counting one (`docsvg-abstract-ops-1`) |
| `allocations`, `allocated_bytes` | Vec growth in the twin |

An instrumented twin is a copy of a kernel's arithmetic, expression for expression, that counts as it goes. It runs beside the kernel on every row and its output is compared with the kernel's bit for bit; `twin_verified` says whether they agreed, and the counts are reported only if they did. Kernels marked `io_only` count only their inputs and outputs. Costs are counted per element (`per_element`, `attribution: exact`); the renderer works on the whole drawing (`whole_document`).

## Fronts {#fronts}

For each family and case, the front is the rows no other row beats on both quality and cost (by default Hausdorff against abstract instructions; compaction trades against bytes, rendering IoU loss against pixels). A front over all cases sums each parameter point's cost and keeps its worst quality. `recommended` is the cheapest row that passes acceptance. `pareto.svg` draws each front: every row a dot coloured by its acceptance with `data-row` naming it, the front joined by a line.

The same plan with the same build gives the same `report.json` and `pareto.svg`, byte for byte. `digest` is the SHA-256 of the report as written with the digest left empty; a report changed after it was written is refused when read.

## External measurements {#external}

A trace is JSON Lines. The first line is the header, every other line one sample of one report row:

```json
{"record":"header","format":"document-svg/kernel-trace","version":"1.0","kind":"measured","kernel":"flatten.adaptive","kernel_version":"1","build_id":"fw-2f9c","target":{"cpu":"cortex-m4","isa":"thumbv7em","compiler":"rustc 1.90","flags":"-C opt-level=3"},"clock":{"id":"dwt-cyccnt","hz":168000000},"instrument":"DWT CYCCNT","code_size_bytes":1184,"metrics":[{"name":"cycles","unit":"cycles"}]}
{"record":"sample","case":"dense","case_sha256":"90c5…","parameters":{"tolerance":0.02},"iteration":1,"warmup":false,"status":"ok","values":{"cycles":41120}}
```

`kind` is `measured` (hardware), `virtual` (an emulator or virtual MCU) or `static_estimate` (a static analyser); the three are kept in separate sets and never mixed into one number. A static estimate names its `tool`, version, `cpu_model` and whether `model_supported`; an unsupported model is recorded as `unsupported` with the reason, and no other CPU's model stands in. Metric units are `cycles`, `instructions`, `ns`, `us`, `ms` or `bytes` and are kept as given.

Each row keeps every successful sample in iteration order with min, median, p90, max and median absolute deviation, lists the outliers by position, and counts warm-ups, failures and timeouts. A row with fewer samples than `min_samples` is `insufficient`, one with none `failed`. When a row's cost was counted per element, the measured whole call is split by each element's share of the counted work, as an estimate with `low` and `high` from the measured minimum and maximum and a note on what it does not apportion.

How a harness would produce one: build the kernel for the target, run each report row's case and parameters through it with a cycle counter (such as DWT CYCCNT) or `perf stat`, and write one sample per iteration; or run `llvm-mca` on the kernel's loop for the target's `-mcpu` and write its estimate. Nothing of this was run or verified here: the fixtures' traces are made-up numbers for the importer's tests.

## Comparing kernels {#compare}

`compare` takes a base report and a candidate report (the same file is allowed) and a kernel from each. Kernels with the same parameters are paired row by row; different kernels of one family are compared at equal quality: for each base row, the cheapest candidate row whose quality metric is at least as good, with no more topology changes. Each pair gets a verdict:

| Verdict | Meaning |
|---|---|
| `improved` | Cheaper, quality no worse |
| `unchanged`, `costlier` | Same quality, same or higher cost |
| `lower_quality`, `faster_but_lower_quality` | Worse in some quality measure, whatever it saves |
| `fails_acceptance` | Fails a limit the base passes |
| `no_candidate_at_this_quality`, `unpaired` | No candidate row to set against the base |

The comparison is `accepted` only with no verdict that loses quality or costs more, `no_change` when everything is unchanged, and `rejected` otherwise. External numbers of a pair are ranked only when both come from the same kind, target, clock, tool and instrument and both are `ok`; otherwise `comparable` is false with the reason, and the code sizes are shown side by side.

## Refused {#refusals}

| Code | Meaning |
|---|---|
| `invalid_plan`, `invalid_trace`, `invalid_report` | Not a document of this format, ids used twice, values out of range, or a report changed after it was written |
| `stale_case` | The SVG is another revision than the plan's `sha256` |
| `unit_mismatch`, `unit_undeclared`, `unsupported_unit` | A length or metric in another unit, a drawing whose declared size disagrees with the plan's scale, or no size at all |
| `unknown_kernel`, `kernel_version_mismatch`, `build_mismatch` | A kernel, version or build this docsvg (or the report) does not have; a trace of another build is not mixed into a report |
| `unknown_parameter`, `missing_parameter`, `unknown_element`, `unknown_case`, `parameters_mismatch` | Names that do not match the kernel, the drawing or the report's rows |
| `case_revision_mismatch`, `plan_mismatch`, `reference_mismatch`, `counter_model_mismatch`, `family_mismatch`, `no_common_case` | Two sides that were not run on the same inputs, reference or counter model |
| `conflicting_duplicate` | The same iteration twice with other content |

AI agents get `run`, `compare` and `import` as the read-only `kernel_eval` tool of `docsvg mcp`; it returns the result and writes nothing.

## Pitfalls {#pitfalls}

> [!WARNING]
> Abstract instructions are not cycles. Two kernels with the same count can run at very different speeds on a real CPU; import measurements to see that, and compare them only on the same target.

> [!WARNING]
> The reference resolves deviations down to `reference.flatten_tolerance`. A kernel set finer than that reads as perfect; keep the reference an order of magnitude finer than anything you sweep.

> [!WARNING]
> `raster.resvg` renders the whole drawing, strokes included, while the other kernels are judged on the fills of the selected elements; keep raster cases to filled shapes.

> [!WARNING]
> A trace is taken as written: docsvg checks that it fits the report (kernel, version, build, case revision, parameters, units) but cannot tell whether the numbers are true.

## Related pages {#related}

- [Fabrication](fabrication.md): the SVG reader and flattening behind `flatten.adaptive`.
- [Work plans](work-plans.md): the work IR behind `flatten.work_ir`.
- [Simulation tests](simtest.md): virtual-time runs and traces from a drawing.
- [Capabilities](capabilities.md): what each runtime offers.
