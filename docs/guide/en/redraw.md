# Draw only the missing lines again

`docsvg redraw` closes the loop between a picture, a pen machine and a photograph. It takes the lines out of a layered picture, lays a photograph of the finished sheet over the plan, checks what a model says is missing against the photograph's own pixels, and leaves a [work run](work-plans.md) that draws only those lines again.

A skipped pen stroke otherwise means drawing the whole sheet again or picking out operations by hand. docsvg calls no model and moves no machine.

## Before you begin {#before}

- A calibrated pen machine and its profile. See [Work plans](work-plans.md).
- A camera, and four or more marks on the work surface whose places you know. A fifth shows an error in the others.

## Take the lines {#lines}

```bash
docsvg layered import poster.png --output poster --adapter fake
docsvg redraw lines poster/layers.json --output lines.svg
```

Only vector layers are kept. Pictures have no lines, text has to be turned into outlines first, and clipped or masked layers would be drawn past their edge; each is listed as left out with its reason. Of a filled shape the outline is drawn. An SVG that already has only lines needs no `redraw lines`.

Then plan the work and draw it:

```bash
docsvg work plan lines.svg --job job.json --profile plotter.json --output plan.json
docsvg work gcode plan.json --profile plotter.json --svg lines.svg --run run.json --output plan.nc
```

`docsvg work reconcile` settles the run from the machine's journal once it is done. A `capture` in the job photographs the sheet at the end.

## Lay the photograph over the plan {#photo}

```json
{"schema": "document-svg/redraw-photo", "schema_version": "1.0", "file": "sheet.jpg",
 "marks": [{"surface": [10, 10], "pixel": [212, 188]},
           {"surface": [410, 10], "pixel": [3810, 240]},
           {"surface": [410, 287], "pixel": [3702, 2760]},
           {"surface": [10, 287], "pixel": [190, 2690]},
           {"surface": [210, 150], "pixel": [2004, 1462]}],
 "max_residual": 4, "tolerance": 1}
```

```bash
docsvg redraw context plan.json --photo photo.json --output look
```

`surface` is where a mark is in the units and axes of the job's surface, `pixel` where it is in the photograph. The camera may stand at an angle. A mark further off than `max_residual` pixels is refused. `tolerance` is how far, in surface units, a line may lie from its planned place.

The folder holds `photo.png`, seen straight from above, `plan.png` of the same size and place, and `context.json`. Give all three to your model. It answers with the lines it finds missing or faint, by `element_id`, and with stray marks.

## Judge and draw again {#judge}

```bash
docsvg redraw judge plan.json --photo photo.json --answer answer.json \
  --run run.json --output again
docsvg work gcode plan.json --profile plotter.json --svg lines.svg \
  --run again/run.json --output again.nc
```

```text
svg-poly-3: to be drawn again
svg-poly-2: not taken: the photograph shows it
1 line(s) to draw again
```

docsvg looks at the photograph along each line a claim names and compares its color with the paper around it. Places where another line passes are left out.

| Standing | Meaning |
|---|---|
| `supported` | Less than half of the line has ink, or the ink is much paler than that of the other lines. It is drawn again |
| `refuted` | The photograph shows the line |
| `cannot_tell` | Too little of the line is on the photograph or away from others |

`redraw.json` has the numbers. Lines that are missing in the photograph and that the model did not name are listed in `not_claimed` for you to look at; they are not drawn. Stray marks are judged too, but a pen cannot take them back. With `--trace` and a [firmware trace index](firmware-trace.md) of the run, each supported line gets what the trace says about it. The exit status is 1 when nothing is to be drawn.

## From Rust {#api}

```rust
use document_svg::redraw::{judge, rectify};

let sheet = rectify(&plan, &photo, &photograph)?;
let (report, run) = judge(&plan, &sheet, &answer, Some(&previous))?;
```

There is no MCP tool. `docsvg redraw schema answer|photo|report` prints the JSON Schemas.

## Not verified {#unverified}

This was tested with photographs made by the test, taken at an angle and under uneven light, and with made-up answers. No machine, camera or model was used.

- How well real light, paper and pens can be told apart.
- How well a model finds flaws.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Do not move the sheet between the drawing and the redrawing.** docsvg cannot see that it moved relative to the machine; the lines would land beside the old ones.

> [!WARNING]
> **Pale pens count as missing.** Ink has to stand out from the paper. Photograph under even light without shadows, and read the numbers before you draw again.

> [!WARNING]
> **Check the G-code before you run it.** The machine's limits are checked against the profile, not against what lies on the table.

## Related pages {#related}

- [Work plans](work-plans.md): planning, simulating and resuming the drawing.
- [Layered design assets](layered.md): layers from one picture.
- [Firmware traces](firmware-trace.md): what the machine did at a line.
