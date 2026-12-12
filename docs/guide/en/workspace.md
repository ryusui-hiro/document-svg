# Visual workspace for reasoning

`docsvg workspace` keeps a one-page scene that a model, a person or a rule changes through typed geometry operations, measures overlaps, margins, distances and angles exactly, and records every change so it can be replayed.

The idea comes from [Visual Sketchpad (NeurIPS 2024)](https://papers.neurips.cc/paper_files/paper/2024/hash/fb82011040977c7712409fbdb5456647-Abstract-Conference.html), where a multimodal model draws while it reasons. Here the drawing is a [visual spec](compose.md) scene of rectangles, text, lines, groups and connectors: a model proposes operations, docsvg applies them, draws the result and answers geometric questions from the drawn outlines, so a measurement is never a guess read off a picture. docsvg does not call a model, and this page does not claim the paper's results for it.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- A scene to start from: a visual spec file (see [Diagrams from a visual spec](compose.md)) or just a canvas size.
- `docsvg workspace schema` prints the JSON Schema, which is also [`schemas/workspace-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/workspace-1.0.schema.json) in the repository. It describes the workspace document, calls, operations, queries, tasks and agent turns.

## Start and change a workspace {#start}

<!-- tabs -->
### Command line

```bash
docsvg workspace init sheet.scene.json --task sheet.task.json --output plan.json
docsvg workspace apply plan.json call.json
docsvg workspace query plan.json queries.json
docsvg workspace render plan.json --output plan.svg --png plan.png --region 0,0,240,180
```

### Rust

```rust
use document_svg::workspace::{parse_request, Workspace};

let workspace = Workspace::from_scene_json(&scene_json, None).map_err(|d| d[0].to_string())?;
let call = parse_request(r#"{"expected_revision": 0, "units": "px", "actor": "ai",
    "ops": [{"op": "move_to", "id": "a", "x": 60, "y": 50}]}"#).map_err(|d| d[0].to_string())?;
let applied = workspace.apply(&call)?;
println!("revision {}: {:?}", applied.revision, applied.diff.changed);
```
<!-- /tabs -->

`call.json` is one call: the revision it was made on, the units its numbers are in, who makes it, and the operations, applied in order, all or none:

```json
{
  "expected_revision": 0,
  "units": "px",
  "actor": "ai",
  "author": "planner-v1",
  "ops": [
    {"op": "move_to", "id": "a", "x": 60, "y": 50},
    {"op": "add_line", "id": "guide", "from": [40, 80], "to": [440, 80], "style": {"stroke_dash": [4, 2]}},
    {"op": "note", "text": "a lines up with the guide", "about": ["a", "guide"]}
  ]
}
```

`apply` writes the workspace back (or to `--output`) and prints the new revision, the diff by element id (added, removed, and changed with the fields that changed and the frame before and after), layout warnings and the task's report.

## Operations {#operations}

Coordinates are canvas coordinates in the scene's units, origin at the top-left corner, y down, also for elements inside a group: docsvg turns them into the group-relative placement the scene stores.

| Operation | What it does |
|---|---|
| `add_rect`, `add_text` | Add a rectangle (with an optional label) or a text, optionally into a group (`parent`) |
| `add_line` | Add a straight line from one point to another, such as an auxiliary line |
| `connect` | Add a connector between two elements; it follows them when they move |
| `group`, `ungroup` | Put siblings into a new invisible group, or dissolve one, without moving anything on the canvas |
| `move_by`, `move_to`, `resize` | Move an element (a group with everything in it) or give it a new size |
| `remove` | Remove an element with its children and the connectors and relations that point at them |
| `set_text`, `set_style` | Change a label or lay style fields over an element's style |
| `snapshot`, `restore` | Keep the scene under a name, or make a kept scene current again |
| `set_task`, `note` | Set or clear the task; write down a remark or a model's judgement, kept with the actor and never counted as a measurement |

Nothing else runs: a call is JSON checked against these operations, and neither the scene nor a call can carry code.

## Revisions and conflicts {#revisions}

Every accepted call raises `revision` by one and adds a log entry with the actor (`manual`, `ai`, `imported` or `rule`), the operations and the SHA-256 of the scene it produced. A call whose `expected_revision` is not the current revision is refused and changes nothing:

```text
conflict: the call was made on revision 0, but the workspace is at revision 1
- revision 1 by Manual: move_to on b
Nothing was changed. Read the workspace again and make the call on revision 1.
```

That is how a person and a model share one scene: what a person moved in the browser is never overwritten by a model that had not seen it. The model reads the workspace again and goes on from the current revision. `docsvg workspace apply` exits with status 3 on a conflict and 1 when a call is not valid, and it checks the file's revision again just before writing it.

## Measure instead of guessing {#queries}

`docsvg workspace query plan.json queries.json` answers a JSON array of queries from the drawn geometry:

| Query | Answer |
|---|---|
| `bbox` | The element's box on the canvas |
| `distance` | The shortest distance between two outlines, with the nearest points; 0 when they meet |
| `intersect` | `disjoint`, `touching`, `overlapping`, `crossing`, `contains`, `within` or `equal`, with the shared box and area for two boxes or the meeting points for two lines |
| `contains` | Whether one holds the other, and the margin on each side (negative where it runs over) |
| `angle` | The angle between two straight lines, the acute angle, and where the lines meet |
| `length`, `area` | A line's or route's length or an outline's perimeter; an area |
| `connected` | Whether connectors or relations lead from one element to another, and the path |
| `overlaps` | Every overlapping pair among some ids or the whole scene, touching pairs on request |
| `elements` | Elements whose box meets a region, `limit` at a time |
| `task` | The task's report |

Each answer carries `source: "computed"`, the scene's `units` and an `exactness`:

- `exact`: rectangles, images (their frames), diamonds, straight lines and polylines, and connector routes.
- `approximate`: an ellipse (a 64-sided polygon; its area is exact), rounded corners (the box), a path with curves or several parts (its bounding box), text (its box, not the ink of its glyphs), a group (the box around it). The `reasons` say which.
- `unknown`: a query that cannot be answered, such as an angle of a curve, with the error.

Edges count as touching within `tolerance`, 0.001 units by default: frames are kept to 1/1000 of a unit, so a finer tolerance means nothing.

## The sheet task {#task}

The first task is placing rectangles on a sheet:

```json
{"kind": "place_on_sheet", "sheet": "sheet", "items": ["a", "b", "c"], "margin": 10, "gap": 5}
```

The report lists, per item, whether it is inside the sheet and its margins; the items that run over (`outside`) or come closer than `margin` to an edge; the pairs that overlap, with the shared area; the pairs closer than `gap`; and ids that do not exist. `solved` is true only when there is none of these. Touching edges are not an overlap, but they are closer than any positive gap.

## Snapshots, forks and replay {#history}

- `snapshot` and `restore` keep and bring back named states inside one workspace; the diff of a restore lists what came back and what went.
- `docsvg workspace fork plan.json --snapshot plan-a --output plan-b.json` starts a new workspace whose log begins at a snapshot (or the current scene), to try another option side by side. Its `base.forked_from` says where it came from.
- `docsvg workspace replay plan.json` applies the log again to the base and checks that every call gives the scene it recorded and that the end is the same state and the same SVG byte for byte. A scene edited outside the workspace is refused when read, since it no longer matches its log; fork it to start a new log from it.

## Views for a model {#views}

`docsvg workspace render` writes the SVG (every element is a `<g>` whose `id` is its element id), optionally the PNG, and prints the structure: the revision, the elements whose box meets the region with their frames, line points and exactness, and the task's report. `--region X,Y,W,H` crops the view; `--limit` bounds the list, which says `truncated` and the total when it was cut. Over MCP and in Rust a view leaves the SVG out, and says why, when it is larger than 2 MiB.

Limits: 200 operations per call, 100 queries per call, 10,000 log entries (then fork), 64 snapshots, 1,000 notes, 1,000 elements per listing, 1,000 overlapping pairs per answer, and a 32 MiB workspace file, besides the visual spec's own limits on elements, depth and text.

## Agents and evaluation {#agents}

docsvg never calls a model. An app puts its model behind the `WorkspaceAgent` trait: each turn it receives an `Observation` (the revision, the task, a view and how its previous calls went) and answers with tool calls (`apply` or `query`), whether it thinks it is done, and the usage it measured. `run_agent` applies the calls, checks the task with docsvg's own geometry after every turn, and stops when it is solved, the agent is done or a limit is reached.

`FakeAgent` answers from a list of turns, so the loop runs in tests and CI with no model, key or download. The same list as a file runs from the command line:

```bash
docsvg workspace run plan.json --turns turns.json --observe structure
```

`--observe` picks one of the three conditions to compare on the same task:

| Condition | The agent is shown | Queries |
|---|---|---|
| `structure` | No drawing: the element list, the task's report and query answers | Answered |
| `image` | The drawing only | Refused and counted as `not_allowed` |
| `image_and_structure` | The drawing, the element list, the report and query answers | Answered |

The report records `solved` (docsvg's check, not the agent's claim), how it stopped, turns, calls, applied, rejected and conflicting calls, queries, the revisions, wall time and the summed usage (input and output tokens and cost as the app reported them).

A live evaluation with a real model is opt-in and runs outside CI. To compare the conditions, run the same tasks with the same model and limits under each condition, several times each, and record for each run: whether it was solved, the number of turns and calls, the rejected and conflicting calls, the time, and the tokens and cost the provider billed. Keep the model, prompt version and date with the results; nothing in this repository reports such results as achieved.

## In the browser and over MCP {#browser}

The WebAssembly package exposes `workspace_apply(workspaceJson, callJson)`, `workspace_query`, `workspace_render` (SVG and structure), `workspace_replay` and `workspace_schema`, so a person's edit in the browser is a call with `actor: "manual"` on the same revisions. PNG is drawn by the native renderer only; the capability table says so.

`docsvg mcp` offers `workspace_render` (a PNG or SVG and the structure, read-only), `workspace_query` (read-only) and `workspace_apply` (one call; with `path` the file inside the server's folders is updated in place, with `workspace` the new document is returned).

## Pitfalls {#pitfalls}

> [!WARNING]
> A measurement is only as exact as its `exactness` says. Ellipses, rounded corners, curves, text and groups are measured by stand-ins; read the `reasons` before relying on a tight fit.

> [!WARNING]
> Text is laid out with fixed character widths, not fonts, so a text box may differ from what a browser draws. Overlaps with text are approximate.

> [!WARNING]
> A call in other units is refused, not converted. Give coordinates in the scene's `units`, and read the revision again after a conflict instead of retrying the same call.

> [!WARNING]
> Editing the scene inside the file by hand breaks its log, and the workspace is then refused when read. Make the change as a call, or fork the edited scene into a new workspace.

## Related pages {#related}

- [Diagrams from a visual spec](compose.md): the scene format and how it is drawn.
- [Anchors and annotations](annotations.md): element ids and coordinate spaces on converted documents.
- [SVG for AI prompts](ai.md): the MCP server and its other tools.
- [Capabilities](capabilities.md): what each runtime offers.
