# Floor plans to robot maps

`docsvg spatial` turns a calibrated SVG or DXF floor plan into a Nav2 occupancy map, a keepout filter mask and a zones file, in metres in the map frame, and reads every file back so each cell can be traced to the drawing element it came from.

The walls, openings, floor, obstacles, keepout and unknown areas, work cells, docks and waypoints are picked out of the drawing by element id, SVG group or DXF layer, never by colour. The drawing becomes metres only through a calibration you give: control points fitted with residuals, or the unit the drawing declares with a stated drawing scale. No ROS, Nav2 or robot runs here: the files follow the Nav2 map_server format, and loading them, planning and driving are left to your robot stack.

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- An SVG or DXF floor plan whose walls, openings and zones are separate elements with ids, in named SVG groups or on DXF layers. Areas must be closed outlines; walls may also be lines with a stated thickness. Text must be converted to paths if it is meant to be geometry.
- Two or more points whose drawing coordinates and map coordinates (in metres) you know, such as building corners measured on site, or a drawing that declares its unit (an SVG `width` in `mm`, `cm` or `in`; DXF `$INSUNITS`) and its scale (1:50, 1:1…).

## Make a map {#quick}

```bash
# Map, keepout mask, zones and manifest from a 1:50 floor plan
docsvg spatial map floor.svg --spec floor.spec.json --output maps/floor1

# Read the folder back and compare every file with the manifest
docsvg spatial verify maps/floor1

# Which cell holds map point (3.2, 1.5), and which drawing elements mark it
docsvg spatial locate maps/floor1 --point 3.2,1.5

# Draw a planner's path back onto the drawing, if it is current
docsvg spatial overlay maps/floor1 --path plan.json --drawing floor.svg --output plan.svg
```

`map` prints the calibration, the map and every finding:

```text
Source: floor-mm.svg (SVG), sha256 2f72f5fe…
Calibration floor1-2026-12: measured, 0.0500000000027 m per drawing unit, largest residual 0.000000566 m
Map: 309 x 280 cells at 0.05 m, origin (-2.55, -3.55) in frame map: 32626 free, 4636 occupied, 49258 unknown; 1296 keepout cells
Regions: 1 dock, 1 free, 1 keepout, 1 obstacle, 2 opening, 1 unknown, 2 wall, 1 waypoint, 1 work_cell; 1 drawn element(s) not selected by any rule
Wrote map.pgm (nav2-map-image)
Wrote map.yaml (nav2-map-yaml)
Wrote keepout_mask.pgm (nav2-keepout-mask-image)
Wrote keepout_mask.yaml (nav2-keepout-mask-yaml)
Wrote zones.json (zones)
Read back: 54 of 54 comparisons passed
Status: ok (not loaded in ROS or Nav2)
```

The exit status is 0 when the map was written and read back as meant, and 1 when it was refused or a read-back failed; `spatial.json` says why either way. `--json` prints the whole manifest. AI agents get the same as the `spatial_map` tool of `docsvg mcp`, and Rust programs as `document_svg::spatial`:

```rust
use std::path::Path;
use document_svg::spatial::{build, load_spec, verify, Status};

let spec = load_spec(Path::new("floor.spec.json"))?;
let manifest = build(Path::new("floor.svg"), &spec, Path::new("maps/floor1"))?;
assert_eq!(manifest.status, Status::Ok, "{:?}", manifest.reasons);
assert!(verify(Path::new("maps/floor1"))?.passed);
```

## The specification {#spec}

The specification is JSON (`schema: document-svg/spatial-spec`, schema `schemas/spatial-1.0.schema.json`; `docsvg spatial schema` prints it):

```json
{
  "schema": "document-svg/spatial-spec",
  "schema_version": "1.0",
  "frame_id": "map",
  "calibration": {
    "revision": "floor1-2026-12",
    "source_sha256": "2f72f5fe9a947525b92782a81d2c25e69d503cd670665070847e54d492acc918",
    "method": "control_points",
    "model": "similarity",
    "drawing_unit": "mm",
    "drawing_scale": 50,
    "max_residual_m": 0.01,
    "control_points": [
      {"id": "A", "drawing": [10, 170], "map": [2.0, -3.0]},
      {"id": "B", "drawing": [250, 170], "map": [12.392305, 3.0]},
      {"id": "C", "drawing": [250, 10], "map": [8.392305, 9.928203]},
      {"id": "D", "drawing": [10, 10], "map": [-2.0, 3.928203]}
    ]
  },
  "rules": [
    {"class": "free", "groups": ["floor"]},
    {"class": "wall", "ids": ["wall-outer"]},
    {"class": "wall", "ids": ["wall-inner"], "thickness_m": 0.1},
    {"class": "opening", "groups": ["openings"]},
    {"class": "obstacle", "id_prefixes": ["column-"]},
    {"class": "keepout", "id_prefixes": ["keepout-"]},
    {"class": "unknown", "ids": ["storage"]},
    {"class": "work_cell", "ids": ["cell-A"], "properties": {"height_m": 0.9}},
    {"class": "dock", "ids": ["dock-1"], "yaw_deg": 120},
    {"class": "waypoint", "id_prefixes": ["wp-"]}
  ],
  "map": {"resolution": 0.05, "padding_m": 0.5},
  "robot": {"name": "my-amr", "footprint_radius_m": 0.25}
}
```

A rule picks elements by `ids`, `id_prefixes`, `groups` (SVG group ids around the element) or `layers` (DXF). Rules are tried in order and the first that matches decides; an element matched by several is reported as `rule-overlap`, a rule that matches nothing as `rule-unmatched`, and a drawn element no rule takes is listed in `unassigned` and left out of the map.

| `class` | Drawn as | On the map |
|---|---|---|
| `free` | Closed outline | Free floor |
| `unknown` | Closed outline | Unknown (not surveyed, not accessible) |
| `wall` | Closed outline, or a centreline with `thickness_m` | Occupied |
| `opening` | Closed outline across the wall (door) | Frees the wall cells it wholly covers |
| `obstacle` | Closed outline, or a centreline with `thickness_m` | Occupied, never cleared by an opening |
| `keepout` | Closed outline | Not on the map: the keepout mask |
| `work_cell` | Closed outline | Not on the map: `zones.json` with its `properties` |
| `dock`, `waypoint` | Any outline (its centre) or a line (its start, heading along it) | Not on the map: a pose in `zones.json` |

`map` sets the resolution (metres per cell, default 0.05), the padding around the regions (default 0.5 m), what lies outside every region (`outside`: `unknown` or `free`), the map_server thresholds (default `occupied_thresh` 0.65 and `free_thresh` 0.196) and `negate`; `origin` with `size_m` fixes the map's bounds instead.

`temporary_keepouts` adds keepout zones that are not on the drawing, each with an `id`, a `polygon` in metres in the map frame and the time it `expires`. They are in the mask and in `zones.json` until you build with `--as-of TIME` after that; [map updates](map-updates.md) write them.

## Calibration and units {#calibration}

Drawing coordinates are SVG user units (the root's `viewBox` units, y down) or DXF drawing units (y up), after every SVG transform. Map coordinates are metres in a ROS REP 103 frame: x forward, y to the left, z up. Nothing is taken as metres by default: an SVG in px, pt or unitless lengths has no physical size, and is measured only through control points.

| `method` | Needs | Result |
|---|---|---|
| `control_points`, `model: similarity` (default) | 2 points or more | Rotation, one scale and a shift; the SVG's downward y is turned up. With 3 or more, residuals measure the fit (`measured`); with exactly 2 the fit is exact and `calibration-unverified` warns |
| `control_points`, `model: affine` | 3 points or more, not on one line | Separate x and y scales and shear for a stretched scan; 4 or more give residuals |
| `declared` | A drawing that declares its unit, `drawing_scale` (N in 1:N), `anchor` (a drawing point and its map position), `rotation_deg` | Nothing is measured: `calibration-unverified` warns |

`spatial.json` records the method, the transform both ways (`frame.drawing_to_map`, `frame.map_to_drawing`: x' = a x + c y + e, y' = b x + d y + f), the scale in metres per drawing unit, the rotation, each control point with where the fit puts it and its residual, the RMS and largest residual, and, when the drawing declares its unit, the drawing scale the fit implies.

## How regions become cells {#raster}

The map is a grid in the map frame, with yaw 0, its origin on the resolution grid. A cell `[col, row]` counts columns from the left and rows from the top of `map.pgm`; its centre is x = origin_x + (col + 0.5) × resolution, y = origin_y + (height − row − 0.5) × resolution, so the image's top row holds the largest y. Two rules mark cells:

- **Touch** (walls, obstacles, keepout and unknown areas): every cell the region overlaps at all. A wall thinner than a cell still closes it, and a keepout zone is never smaller than drawn.
- **Centre** (floor and openings): cells whose centre lies inside the region. A region's rings combine by the even-odd rule, so a ring inside another is a hole.

Later entries win: outside, free, unknown, opening, wall (unless an opening covers all of the wall in that cell), obstacle. A wall cell at a door jamb, which the door covers only in part, stays occupied. Draw a door across the whole wall thickness, a little beyond both faces.

| State | Pixel (`negate: 0`) | map_server reads |
|---|---|---|
| Free | 254 | 0 |
| Occupied | 0 | 100 |
| Unknown | 205 | -1 |

Keepout zones go to `keepout_mask.pgm` on the same grid: 0 (read as 100, keep out) inside, 254 (read as 0) elsewhere. Other thresholds give other greys, chosen so that map_server reads each back as meant; `raster.values` records them.

The greys are read back under the trinary rule of Nav2 Jazzy's map_server (`nav2_map_server/src/map_io.cpp`, `loadMapFromFile`): a pixel v becomes the float v / 255 (1 − v / 255 unless `negate: 1`), which is occupied when it is ≥ `occupied_thresh`, free when it is ≤ `free_thresh` and unknown between, compared as single-precision floats. A grey that lands exactly on a threshold therefore reads as that threshold's state: with `negate: 1` and `free_thresh` 0.2, 51 is free. Earlier releases such as Humble compare strictly in double precision in their source (occupied when > `occupied_thresh`, free when < `free_thresh`), and read 51 there as unknown. The greys written are chosen so that each reads as the same state under Jazzy's float rule and Humble's strict double rule, so unknown is written as 52, which both read as unknown. Thresholds under which no 8-bit grey reads as one of the three states under both rules (for example `negate: 1`, `free_thresh` 0.2 and `occupied_thresh` 0.2000001, or `free_thresh` 0, below which Humble reads nothing as free) are refused with `out-of-range`, naming the state, and nothing is written. The default thresholds put no grey on a threshold, so their files are unchanged. This contract was written from the Jazzy and Humble sources; no map_server was run to check it.

The Jazzy rule is also checked against the program itself, not only its source. `scripts/record-nav2-jazzy-map-server.py` has a running Jazzy `map_server` load, through its `load_map` service, a PGM holding every grey 0–255 under 534 threshold cases (both `negate` values, the defaults, the boundary cases above, and both thresholds on every k/255), and `tests/fixtures/spatial/nav2-jazzy-map-server.record.txt` keeps what each pixel became, with the container image digest and the package version (`ros-jazzy-nav2-map-server` 1.3.14). The unit tests hold the read-back rule and the greys `docsvg spatial map` writes to that record, and the `Nav2 map_server record` workflow runs the load again and compares. The record covers map_server's loading of the image only: Costmap2D, planners, simulation and real robots are not covered, and Humble's rule is still taken from its source.

## Files and read-back {#outputs}

| File | What it is |
|---|---|
| `map.pgm`, `map.yaml` | The occupancy map for nav2_map_server: binary 8-bit PGM and its YAML (`image`, `mode: trinary`, `resolution`, `origin [x, y, 0.0]`, `negate`, `occupied_thresh`, `free_thresh`) |
| `keepout_mask.pgm`, `keepout_mask.yaml` | The Nav2 keepout filter mask, only when there are keepout zones |
| `zones.json` | Zones, work cells, docks and waypoints in metres in the map frame, each with its element id, group or layer |
| `spatial.json` | The manifest: source and its SHA-256, revisions, frame, calibration, rasterisation rules, regions with their drawing geometry, checks, files and read-back. Schema: `schemas/spatial-1.0.schema.json` |

The same drawing and specification write the same bytes. Each map is read back by a PGM and YAML reader that shares no code with the writer, and compared: file hashes, the YAML fields, the image size, the count of free, occupied and unknown cells under map_server's own trinary rule, the keepout cell count, and for each region a probe cell well inside it, found through the YAML's origin and resolution, whose state must be the region's and whose centre, taken back through the inverse transform, must lie in the region's drawing element. `docsvg spatial verify` runs the same comparisons later; `locate` gives the cell, its state and the elements that mark it.

`revision` ties everything together: the drawing's SHA-256, the specification's, the calibration revision and a geometry revision over the rules and the drawn regions. `zones.json` repeats it.

## Loading in Nav2 {#nav2}

These steps are how the files are meant to be used; they are not run by docsvg's tests, so check them against your Nav2 version. The YAML follows the nav2_map_server format of ROS 2 Humble and Jazzy.

```yaml
map_server:
  ros__parameters:
    yaml_filename: "maps/floor1/map.yaml"
filter_mask_server:
  ros__parameters:
    frame_id: "map"
    topic_name: "/keepout_filter_mask"
    yaml_filename: "maps/floor1/keepout_mask.yaml"
costmap_filter_info_server:
  ros__parameters:
    type: 0
    filter_info_topic: "/costmap_filter_info"
    mask_topic: "/keepout_filter_mask"
    base: 0.0
    multiplier: 1.0
global_costmap:
  global_costmap:
    ros__parameters:
      filters: ["keepout_filter"]
      keepout_filter:
        plugin: "nav2_costmap_2d::KeepoutFilter"
        enabled: true
        filter_info_topic: "/costmap_filter_info"
```

`nav2.keepout.filter_info` in `spatial.json` gives the `type`, `base` and `multiplier` above. Docks and waypoints in `zones.json` are poses in the `map` frame, x and y in metres and yaw in radians, for your own goal or docking configuration.

Not verified here: loading the files in a running map_server or costmap filter, planning or driving with any robot, simulated or real, and whether the robot fits through doors and corridors along a route. The only footprint check is static: with `robot.footprint_radius_m` or `robot.footprint`, each dock and waypoint says whether every cell under the footprint at that pose is free and outside keepout zones (`footprint_clear`).

## Paths back onto the drawing {#overlay}

A planner's result comes back as JSON in the map frame:

```json
{
  "schema": "document-svg/spatial-path",
  "frame_id": "map",
  "calibration_revision": "floor1-2026-12",
  "status": "succeeded",
  "planner": "nav2 NavFn, my config",
  "poses": [[2.549, -0.951], [3.848, -0.201], [4.763, 3.214]]
}
```

`docsvg spatial overlay` draws it into the original SVG (with `--drawing`, which must be the file the map was built from) or over the regions drawn from the manifest, and reports the occupied, unknown and keepout cells it passes through. It draws nothing when:

| Code | Why |
|---|---|
| `planning-failed` | `status` is anything but `succeeded`: a failure is reported as a failure, never as an empty path |
| `empty-path` | Success with fewer than two poses |
| `status-missing` | The path does not say whether planning succeeded |
| `frame-mismatch` | Another frame, or none |
| `revision-missing`, `revision-mismatch` | No calibration revision, another one, or another `geometry_revision`: the path is stale for this drawing |
| `map-changed`, `drawing-changed` | The map files or the drawing are not those the manifest recorded |

Poses may also be `{"x": …, "y": …}` or `{"pose": {"position": {"x": …, "y": …}}}` (as in `nav_msgs/Path`), with `header.frame_id` for the frame.

## What is checked {#checks}

Nothing but `spatial.json` is written, and the reasons are listed, when:

| Code | Meaning |
|---|---|
| `calibration-missing` | No calibration |
| `calibration-insufficient` | Too few control points, points that coincide or lie on one line, or no anchor |
| `calibration-residual` | A control point is further from the fit than `max_residual_m` (default 0.02 m) |
| `calibration-stale` | `source_sha256` is not this drawing's |
| `calibration-mirrored` | The fit mirrors the drawing |
| `scale-unknown` | `declared` on a drawing with no unit (px, pt, unitless) or without `drawing_scale` |
| `unit-mismatch` | `map_unit` other than `m`; the drawing declares another unit than `drawing_unit`, or none; the fit disagrees with `drawing_scale` by more than 1 % |
| `out-of-range`, `map-too-large` | Resolution, thresholds, thickness or footprint out of range; more than 67,108,864 cells |
| `open-region`, `thickness-required`, `degenerate-region` | An area that does not close; an open wall or obstacle without `thickness_m`; an outline with no area |
| `unsupported-geometry` | An element a rule selects that cannot be read (DXF splines, blocks, SOLID fills; SVG images) |
| `rule-invalid`, `spec-invalid`, `nothing-to-map` | A rule that selects nothing or misuses a field; an inconsistent specification; nothing selected |
| `temporary-keepout` | A temporary keepout without an id of its own, an area or a readable `expires` |

Warnings (`calibration-unverified`, `calibration-unbound` when `source_sha256` is not given, `control-point-outside-drawing`, `implausible-size`, `opening-not-convex`, `region-outside-map`, `pose-blocked`, `footprint-blocked`, `rule-overlap`, `rule-unmatched`) do not stop the map. Text, and elements no rule selects, are listed as not used.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A picture of a floor is not a calibrated floor.** px and pt are screen and page units. Without control points or a declared unit and drawing scale nothing is written; measure two or three points on site rather than trusting a printed scale bar.

> [!WARNING]
> **Meaning comes from ids and layers only.** A grey fill is not a wall and a red one is not a keepout zone until a rule says so. Check `unassigned` and `rule-unmatched` after each run.

> [!WARNING]
> **A free cell under a dock is not a reachable dock.** The footprint check is static, at the pose only. Whether a robot gets there, through which doors, is for a planner and a robot run, which docsvg does not do.

> [!WARNING]
> **Not loaded in ROS.** The files follow the map_server format and read back under its rules here, but no map_server, costmap or planner was started. Try them in simulation before a real robot.

## Related pages {#related}

- [Map updates from a robot's round](map-updates.md): differences the laser confirms, and a proposal for a new map.
- [Fabrication](fabrication.md): Outlines in real units to plates, with the same SVG and DXF reading.
- [CAD, PCB and 3D](cad.md): Viewing DXF, DWG and other CAD files as SVG.
- [SVG for AI prompts](ai.md#assistants): The `docsvg mcp` tools, including `spatial_map`.
- [Command line](cli.md): Every `docsvg` command.
- [Robot recordings on the floor plan](robotlog.md): a robot's camera recording read with positions, and findings placed on this map.
