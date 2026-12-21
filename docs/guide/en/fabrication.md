# Fabrication: outlines to parts

`docsvg fabricate` turns the closed outlines of an SVG or DXF drawing into a plate of a given thickness with round through holes, in real units, and checks every file it writes by reading it back.

The result is a fabrication document, `fabrication.json`, that keeps apart where the outline came from, its unit and scale, the outline itself, the values you gave, anything a model proposed, and the operations that were actually performed. Change a value and the part is made again from those operations, without opening the drawing. Beside it come a mesh to print (STL, OBJ), the 2D outline to cut (DXF) and a picture to look at (SVG).

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- A drawing whose outlines are closed: SVG paths and shapes, or DXF polylines, circles, arcs and lines that meet end to end. Text must be converted to paths first.
- The real size: either the drawing declares it (an SVG `width` in `mm`, `cm` or `in`; DXF `$INSUNITS`) or you give a scale or a width.

## Make a plate {#quick}

```bash
# 120 x 60 mm plate drawn in mm, 3 mm thick, with a 6 mm hole 20 mm from the lower left corner
docsvg fabricate plate.svg --output out --thickness 3 --hole 20,20,6

# A logo drawn at screen size, made 120 mm wide and 5 mm thick, as STL, OBJ and DXF
docsvg fabricate logo.svg --output logo --width 120 --thickness 5 --formats stl,obj,dxf,svg

# The same part 8 mm thick, from the operations, without the drawing
docsvg fabricate --plan out/fabrication.json --set thickness=8 --output out-8mm
```

The command prints the size of the part, every finding, each file with what it is for, and whether it read back within the tolerance:

```text
Part: 120.0000 x 60.0000 x 3.0000 mm, 1 body, 2 hole(s), volume 21365.2365 mm^3
- Warning dxf-r12-units [profile.dxf]: DXF R12 tools may ignore or drop unit headers. Import as mm (fabrication.json frame.unit) and verify dimensions.
Wrote fabrication.json (operation-history, fabrication-json): not read back
Wrote part.stl (mesh, stl): read back within tolerance
Wrote profile.dxf (profile2d, dxf): read back within tolerance
Wrote preview.svg (visual-preview, svg): not read back
Status: ok
```

The exit status is 0 when every file read back within the tolerance and 1 when the part was refused or a read-back failed; `fabrication.json` says why either way. `--json` prints the whole document.

AI agents get the same as the `fabricate_profile` tool of `docsvg mcp`, and Rust programs as `document_svg::fabrication::fabricate`:

```rust
use std::path::Path;
use document_svg::fabrication::{HoleSpec, PlanOptions, fabricate};

let options = PlanOptions {
    thickness: 3.0,
    holes: vec![HoleSpec { x: 20.0, y: 20.0, diameter: 6.0 }],
    ..PlanOptions::default()
};
let document = fabricate(Path::new("plate.svg"), Path::new("out"), &options, None)?;
```

## Send a part to a 3D printer slicer {#3mf}

```bash
docsvg fabricate plate.svg --thickness 3 --formats 3mf --output print
```

Open `print/part.3mf` in your slicer (PrusaSlicer, Bambu Studio, Cura and others read 3MF). Unlike STL, the 3MF file states its unit (`frame.unit` of `fabrication.json`) on the model, so the slicer does not have to guess between millimetres and inches. The mesh is the same closed solid as `part.stl`, in the part's unit, with Z up and the bottom at z = 0. It is read back with the 3MF reader of `docsvg` like the other meshes.

## Import a part into Blender {#glb}

```bash
docsvg fabricate plate.svg --thickness 3 --formats glb --output prop
docsvg fabricate --plan prop/fabrication.json --set thickness=6 --output prop-6mm
```

Open `prop/part.glb` in Blender using **File → Import → glTF 2.0**. The placed point `(x, y, z)` becomes `(x, z, -y)` in metres, without mirroring or recentering. Read-back reverses this rotation and checks the float32 mesh against the original tolerance. The default exports remain STL, DXF and SVG.

The node’s `extras` identify the source revision by SHA-256 and point to the contours and operations in `fabrication.json`, not a local path or embedded drawing. The single part’s `partId` stays the same for edits to this recipe, not for different drawing bytes. Keep the recipe to regenerate the part; GLB itself is not parametric CAD.

| `extras` key | Value |
|---|---|
| `partId` | `sha256:<source SHA-256>#part` |
| `sourceSha256` | SHA-256 of the drawing the recipe was made from |
| `recipe` | `fabrication.json` |
| `contours`, `operations`, `creationOperation` | JSON Pointers into the recipe: the outline, every operation and the extrusion that made the solid |
| `frameUnit`, `origin` | The recipe’s unit and origin |
| `placedAxes`, `metresPerUnit` | Where each glTF axis comes from (`["x", "z", "-y"]`) and the scale: glTF = (x, z, −y) × `metresPerUnit` |

To go back to the recipe’s frame, take (x, −z, y) and divide by `metresPerUnit`. This is a rotation, not a mirror, so the faces keep their winding and point outwards. The file holds one mesh with positions and indices only: no external URIs, extensions, materials, textures, normals or animation. docsvg’s tests check the file against the glTF 2.0 rules a test can check (header, chunk lengths and padding, buffer and view lengths, accessor bounds, index range) and read it back on their own; A CI job also checks the plate of these tests, in mm, in inches and rebuilt at another thickness, with the Khronos glTF Validator and allows no errors or warnings (`scripts/validate-glb.cjs`). The same job then imports each file with Blender’s own glTF importer (Blender 5.3.1, the `bpy` module) and checks the part Blender makes (`scripts/check-glb-blender.py`): one object named `part` with the node’s `extras` as custom properties, the size, every corner and no mirrored one, the hole’s centre and radius, a closed mesh whose faces point out of the material, and the volume. To check a file of your own the same way, run that script with Blender’s Python.

## Size, units and axes {#units}

An SVG `px`, `pt` or unitless length is a screen or page unit, not a physical one, so docsvg does not take it as a size. Where the size comes from is recorded as `frame.scale_status`:

| `scale_status` | When | What to do |
|---|---|---|
| `declared` | The SVG root has `width`/`height` in `mm`, `cm` or `in`, or the DXF declares `$INSUNITS` | Nothing |
| `specified` | `--scale` (part units per drawing unit) | Nothing |
| `fit-width` | `--width`: the profile is scaled uniformly to that width | Nothing |
| `estimated` | `--assume-css-units`: px at 96 per inch; a warning says it is an estimate | Check the size before cutting |
| `required` | None of the above | Give `--scale` or `--width`: nothing is made |

`--unit` picks the part's unit (`mm`, `cm`, `m`, `in`; default `mm`). The part's x is the drawing's x; its y points up, so an SVG (whose y points down) is mirrored in y; z is the extrusion, from 0 to the thickness. `--origin` puts (0, 0) at the lower left of the profile (`bbox-min`, the default), its centre (`bbox-center`) or the drawing's own origin (`source`). Hole positions are in this frame. Every transform in the SVG (scale, rotation, nested groups, the root `viewBox`) is applied before measuring.

`--tolerance` (default 0.01 mm) is how far curves may be flattened and how far a measured value may differ from the specified one. Round outlines (SVG circles, DXF circles) are recognised and cut as true circles at that tolerance.

## What is checked {#checks}

Contours nest by containment: one inside another is a hole, one inside a hole is an island. Nothing is made, and `fabrication.json` lists the reason and the element or entity it came from, when:

| Code | Meaning |
|---|---|
| `open-contour` | A contour does not close (ends further apart than the tolerance) |
| `self-intersection` | A contour crosses or touches itself |
| `contours-cross` | Two contours, or a hole and a contour, cross or touch |
| `hole-outside-material`, `hole-overlaps` | A hole is off the material, or swallows another contour |
| `too-thin`, `feature-too-small` | A wall, gap or hole is narrower than `--min-feature` (default 0.5 mm; 0 turns it off) |
| `scale-required` | The size is unknown |
| `unsupported-geometry` | SVG text or images, DXF splines, blocks or solids, which docsvg cannot use; `--skip-unusable` leaves them out and lists them |

Gaps within the tolerance are closed, repeated vertices merged and a contour drawn twice used once; each is reported as `repaired`. Text, dimensions and hatches in a DXF are annotations and are listed as ignored.

## Operations and regeneration {#operations}

The operations are a closed set, stored as JSON in `operations`:

| `op` | Does |
|---|---|
| `profile` | Takes outline contours by id as the profile |
| `extrude` | Extrudes the profile along +z by `distance` |
| `hole` | Cuts a round through hole at `center` with `diameter` |
| `placement` | Turns the finished part about +z by `rotate_deg`, then moves it by `translate` |

A number may be a value or `{"param": "thickness"}`, the name of an entry in `parameters`. `--set NAME=VALUE` (or `set` in the MCP tool) changes a parameter; the part is made again from the stored outline and operations, and the drawing is not read. The outline stays as extracted: `source.sha256` says which file it came from.

## Files and what each is for {#outputs}

| File | `capability` | What it is |
|---|---|---|
| `fabrication.json` | `operation-history` | The operations and parameters: edit and run again. Schema: `schemas/fabrication-1.0.schema.json` |
| `part.stl`, `part.ascii.stl`, `part.obj` | `mesh` | A closed triangle mesh in the part's unit, placed. Printable, but without operations or parameters |
| `part.glb` | `mesh` | Closed mesh in metres, Y up. Import it as glTF 2.0. |
| `part.3mf` | `mesh` | The same closed mesh as a 3MF package that declares the part's unit, for 3D printer slicers |
| `profile.dxf` | `profile2d` | The 2D cutting outline (DXF R12, `$INSUNITS` set, holes on layer `CUT_INNER`, round holes as circles), before placement |
| `preview.svg` | `visual-preview` | A top view to look at; not a manufacturing file |

**Check the DXF import unit.** Keep `fabrication.json` with the original profile and use `frame.unit`, not the source drawing’s unit. Read-back checks the file just written. R12 tools may ignore `$INSUNITS` or drop it and `$MEASUREMENT` on re-save without changing any coordinates. For example, a 120 mm plate exported with `--unit in` is about 4.724409 drawing units wide. Import it as inches and confirm the width is 120 mm after conversion, not 4.724409 mm.

Each mesh and DXF is read back from disk by a reader that shares no code with its writer and measured: width, depth, thickness, volume, whether every edge joins two triangles wound the same way, and a cross-section at half the thickness that gives the number of bodies and holes and each hole's centre and diameter. The comparisons are stored in `result.outputs[].readback`; a difference larger than the tolerance makes the status `readback-failed`. No STEP or other B-rep solid is written (`capabilities.brep` is false).

## Proposals from a model {#proposals}

A model can propose parameters and operations, for example "make it 5 mm thick and add a 4 mm hole at the lower left":

```json
{
  "origin": "model name and version",
  "prompt": "Make it 5 mm thick and add a 4 mm hole at the lower left",
  "parameters": {"thickness": 5, "mount.x": 10, "mount.y": 10, "mount.diameter": 4},
  "operations": [
    {"op": "profile", "id": "profile", "contours": ["c1", "c2"]},
    {"op": "extrude", "id": "extrude", "profile": "profile", "distance": {"param": "thickness"}},
    {"op": "hole", "id": "mount", "target": "extrude", "center": [{"param": "mount.x"}, {"param": "mount.y"}], "diameter": {"param": "mount.diameter"}}
  ]
}
```

`--proposal FILE` records it in `proposal`, apart from the plan; `--accept-proposal` uses its parameters and operations. A proposal is data. Anything outside the operations above, such as a CadQuery or OpenSCAD script, rejects it with a reason, and docsvg never runs it. To use such code, translate it into these operations, or run it in an isolated executor outside docsvg and bring back only its result. Authentication, model calls and machine control are not part of docsvg either.

## Evaluating a model, outside CI {#live-evaluation}

The tests use fixed synthetic drawings and fixed operations; no model runs in CI. To measure a model, run it yourself:

1. Pick drawings with known sizes and write each request with its target values (for example "120 mm wide, 5 mm thick, 6 mm holes 10 mm from each corner").
2. Ask the model for a proposal in the format above, and save it unchanged.
3. Run `docsvg fabricate DRAWING --proposal PROPOSAL --accept-proposal --output runs/MODEL/CASE`.
4. Run it again with a changed parameter (`--plan runs/MODEL/CASE --set thickness=8`) to see whether the result can still be edited.

For each case record the model and its version, the request, whether a proposal applied (generation success rate), the readback comparisons against the values you asked for (not against what the model says it did), whether the change of parameter regenerated, and the refusal codes when it failed. A preview that looks right is not a success: only the measured comparisons count.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A drawing without a declared size is not measured.** px and pt are screen and page units. Give `--scale` or `--width`, or accept an estimate with `--assume-css-units` and check it. See [Size, units and axes](#units).

> [!WARNING]
> **Outlines, not fills or strokes.** The geometry is each path's centreline; stroke width and fill colour are not used, and text must be converted to paths. Contours that touch are refused rather than merged.

> [!WARNING]
> **Through holes in one plate only.** One profile, one extrusion, round through holes and a placement: no blind holes, chamfers, several heights or B-rep output yet.

> [!WARNING]
> **The preview is a picture.** Cut from `profile.dxf` and print from the mesh; `preview.svg` is only for looking.

## Related pages {#related}

- [CAD, PCB and 3D](cad.md): Viewing CAD and 3D files as SVG, and extruding SVG with `reverse`.
- [SVG for AI prompts](ai.md#assistants): The `docsvg mcp` tools, including `fabricate_profile`.
- [Command line](cli.md): Every `docsvg` command.
- [Rust](rust.md): Calling document-svg from Rust.
