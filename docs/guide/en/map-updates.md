# Map updates from a robot's round

`docsvg robotlog deviations` finds where a robot's surroundings differ from the floor plan, and `docsvg spatial update` turns the differences a person accepted into a proposal for a new Nav2 map, with every changed cell tied to its evidence.

A floor plan ages: a pallet stands in the aisle, a door stays shut, a column was taken down. A model that compares the camera's recording with the drawing can say what differs and when. It is not asked where. The place comes from the recorded pose and the laser, and what the laser does not confirm gets no place. Nothing is sent to a robot: the result is a folder of files beside the present map.

## Before you begin {#before}

- A recording that can be [read with positions](robotlog.md), with a `LaserScan` topic, and the camera's horizontal field of view.
- The folder [`docsvg spatial map`](spatial.md) wrote, with the drawing and the specification it was made from. The robot was localised in that same map.

## Find the differences {#deviations}

```bash
docsvg robotlog schema --deviations > deviations.schema.json
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 0 --end 6 --fps 1 --output reads/1
docsvg robotlog deviations run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --laser /scan --camera-fov 60 --deviations deviations.json --read reads/1 \
  --map maps/floor1 --drawing floor.svg --output changes.json
```

Give the model the frames in `reads/1`, the drawing and the schema. Each difference in `deviations.json` says what, when, how long it seems to last and from where to where across the frame:

```json
{"id": "pallet", "kind": "obstacle", "persistence": "temporary",
 "start_seconds": 0.8, "end_seconds": 1.2, "frame_seconds": 1.0,
 "text": "A pallet stands in the aisle.",
 "image_left": 0.32, "image_right": 0.68, "confidence": null}
```

```text
located pallet (obstacle): 45 laser return(s) 2.00925 m from the camera
unlocated shelf (not_confirmed): no laser ray passes through an obstacle of the drawing there; walls are not taken off
1 located, 1 not. A person accepts or rejects each; docsvg spatial update makes a map proposal from the accepted ones.
```

| `kind` | The laser confirms it when |
|---|---|
| `obstacle` | Three or more returns in that direction lie together on floor the map has as free, more than 0.15 m from anything occupied. The area is the smallest rectangle around them, 0.1 m wider on every side |
| `closed_door` | Three or more returns lie inside an `opening` of the drawing. The area is that opening |
| `missing` | Three or more rays pass through an `obstacle` of the drawing and end behind it, and fewer returns come from it. The area is that obstacle |

A located one is an [annotation](annotations.md) with its area, waiting for a person's review. The others are listed as `unlocated` with their words and the reason, are not in `changes.json` and cannot reach a map; the exit status is then 1. Beside `not_confirmed` the reasons are those of [findings](robotlog.md#findings).

## Accept or reject {#review}

```bash
docsvg manifest floor.svg --output anchors/floor
docsvg session open --manifest anchors/floor/manifest.json --session-id s-1 --level review \
  --annotations changes.json --output s-1.json
docsvg session replay s-1.json decisions.json --manifest anchors/floor/manifest.json --output s-1.json
```

`decisions.json` holds the `approve` and `reject` commands of the [session](sessions.md#open), each with who decided. A person can also change an area before accepting it, for example to the whole pallet: the map uses the area as it is on the drawing after the review.

## Propose a map {#update}

```bash
docsvg spatial update maps/floor1 --drawing floor.svg --spec floor.spec.json \
  --annotations s-1.json --expires 2026-12-24T18:00:00+09:00 --permanent door \
  --output maps/floor1-proposal
```

```text
pallet: pallet temporary keepout: 112 cell(s) open -> keepout
door: door-1 taken off the drawing: 64 cell(s) free -> occupied
column: column-1 taken off the drawing: 88 cell(s) occupied -> free
note: a proposal: the present map is as it was, and nothing was sent to a robot
note: a keepout does not end by itself: Nav2 knows no expiry. Build again with docsvg spatial map --as-of when it has passed
proposed: 264 cell(s) differ, 9 region(s) as before, in maps/floor1-proposal
```

| Accepted as | What changes |
|---|---|
| `temporary` obstacle or closed door | A keepout zone in the specification (`temporary_keepouts`) that ends at `--expires`. The drawing stays |
| `permanent` obstacle | A `<polygon id="as-built-…">` before `</svg>`, and an obstacle rule for it |
| `permanent` closed door | The opening is taken off the drawing, so its wall closes |
| `permanent` missing obstacle | The obstacle is taken off the drawing |
| `temporary` missing obstacle | Nothing: it stays on the map |

`--temporary ID` and `--permanent ID` decide in place of the model; one marked `unclear` is not used until you do. The rest of the drawing's file stays byte for byte. An element that is a group, has no id of its own or is referred to elsewhere is not taken off, and a DXF is not edited: the change is then listed with `applied: false` and `by_hand` saying why, it is not in the new map, and the exit status is 1.

## Read the proposal {#proposal}

| File | What it is |
|---|---|
| `update.json` | Each change with its evidence and cells, and each annotation that was not used with the reason |
| `spec.json`, `floor.revised.svg` | The specification and, when it changed, the drawing of the new map |
| `map/` | The new map, built and read back as by `docsvg spatial map` |

Every change lists the recording's SHA-256 and seconds, the video frame and the laser scan it rests on, and its cells as `[row, first column, last column]` from the top of the new image:

```json
{"layer": "keepout_mask", "from": "open", "to": "keepout", "cells": 112,
 "runs": [[194, 119, 119], [195, 117, 120], …]}
```

The proposal is refused, and nothing is left in the folder, when a cell changed that no accepted difference explains, when another region would change, when an added element is not where it was accepted, or when the drawing, the specification or the annotations are not those of the map. The schema is `schemas/spatial-1.0.schema.json`.

## When a keepout ends {#expiry}

```bash
docsvg spatial map maps/floor1-proposal/floor.revised.svg --spec maps/floor1-proposal/spec.json \
  --as-of 2026-12-25T00:00:00+09:00 --output maps/floor1-next
```

`--as-of` leaves out the temporary keepouts that have ended by then. Without it they are all in the map, so the same files always give the same map.

## From Rust {#api}

```rust
use document_svg::spatial::update::{UpdateOptions, propose};

let options = UpdateOptions { expires: Some("2026-12-24T18:00:00+09:00".into()), ..Default::default() };
let update = propose(map, drawing, &spec, &document, &notes, &options, output)?;
for change in &update.changes {
    println!("{}: {:?}", change.annotation, change.changed);
}
```

`robotlog::locate_deviations` does what `docsvg robotlog deviations` does. There is no MCP tool for either.

## What is not verified {#unverified}

This was checked with a synthetic round and made-up answers, without a robot, ROS or a model:

- Whether a model can tell temporary from permanent in a recording, and how well it finds the edges of a thing in a frame.
- The cost of showing a model a long round.
- Real lasers and localisation. The 0.15 m tolerance is a fixed choice, not a measured one.
- The new map in a running Nav2.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A laser sees the near side only.** The area of an obstacle is the part the scan met, not its depth. Widen it to the whole thing before you accept it.

> [!WARNING]
> **Nav2 does not know the expiry.** A keepout stays until a map without it is loaded. Build again when it has ended.

> [!WARNING]
> **A shifted pose looks like a new wall.** A robot that is lost by more than 0.15 m sees obstacles everywhere. Several differences along the walls at one time point to the localisation, not the floor.

> [!WARNING]
> **Opening floor is the riskier change.** Taking a missing obstacle off lets a robot drive there. The laser saw through it at one height; check on site.

## Related pages {#related}

- [Robot recordings on the floor plan](robotlog.md): reading the recording and placing findings.
- [Floor plans to robot maps](spatial.md): the specification, the map and its checks.
- [Annotation sessions](sessions.md): who accepted what.
- [Command line](cli.md): every `docsvg` command.
