# Make labelled pictures for a robot from a drawing

`docsvg labelled` turns the drawing of a tray, a shelf or a cell into training pictures with labels. It changes the layout one thing at a time and draws a mask of each scene. Your own image model makes the pictures, a model or a person inspects them, and only those that pass go into the dataset.

Labelling photographs is slow, and rare cases such as a part in the wrong slot hardly ever turn up. Generated pictures do not always show what was asked for, and then the label is wrong. docsvg calls no model and trains nothing.

## Before you begin {#before}

- A still SVG in which every thing to label has an `id`. [Convert](cli.md) other drawings first and give the elements ids.
- An image model of your own that takes a mask or an outline as a condition. See [Spatial conditions](conditions.md).

## Make the scenes {#scenes}

```json
{"schema": "document-svg/labelled-plan", "schema_version": "1.0",
 "drawing": {"path": "tray.svg", "revision": "B"}, "width": 1024, "height": 768,
 "regions": [{"id": "bracket", "name": "a steel bracket"},
             {"id": "spacer", "name": "a blue round spacer"}],
 "protect": ["label"],
 "vary": {"swap": ["bracket", "spacer"], "remove": ["spacer"]},
 "scenes": [{"id": "blocked", "changes": [
   {"do": "add", "id": "box", "name": "a cardboard box", "rect": [100, 85, 30, 20]}]}]}
```

```bash
docsvg labelled scenes plan.json --output scenes
```

| Key | What it makes |
|---|---|
| `vary.swap` | A scene for every two of these, with their places traded |
| `vary.remove` | A scene for each of these, without it |
| `scenes` | Scenes of your own from `move`, `swap`, `remove` and `add` |

The drawing as it is becomes the scene `base`. Every scene has a folder with `layout.svg`, `outline.png`, `mask.png`, `id-mask.png` and `manifest.json`. A mask value stands for the same thing in every scene. Lengths are in the drawing's units.

## Prepare your pictures {#prepare}

Make pictures from the scenes with your model, then say which is of which scene:

```json
{"schema": "document-svg/labelled-images", "schema_version": "1.0",
 "images": [{"id": "0001", "file": "0001.png", "scene": "swap-bracket-spacer",
   "generator": {"provider": "…", "model": "…", "seed": "7", "terms": "…"}}]}
```

```bash
docsvg labelled prepare scenes --images images.json --output pictures
```

docsvg lays the elements in `protect` back over each picture, so that texts and labels are exact, and scales the mask to it. A picture with other proportions than its scene, or used twice, is listed as `unusable`. `contexts/0001.json` tells an inspector what to expect in each region.

## Have them inspected {#inspect}

Give the picture and its context to a model, with `answer_schema` as the structured output. For every region it says `match`, `wrong`, `missing` or `unclear`, and it lists things nobody asked for in `extras`. A person answers in the same form, with `"inspector": "person"`.

```bash
docsvg labelled collect pictures --answers answers/*.json --output dataset
```

A picture gets in only when every inspection of it is `match` throughout and names no extras. One nobody inspected stays out. `dataset.json` keeps for each image the drawing and its revision, what was changed, the hashes of the conditions, the generator with its seed and terms, and who inspected it. Rejected pictures are listed with the reasons.

## Measure the inspector {#agreement}

Have a person inspect some of the pictures too, whatever the model said about them:

```bash
docsvg labelled agreement pictures --answers answers/*.json people/*.json
```

```json
{"model": "gpt-6.3-astra", "regions": {"compared": 600, "agreed": 571,
 "passed_wrongly": 9, "refused_wrongly": 20, "rate": 0.9517}}
```

`passed_wrongly` is the number to watch: the person refused it and the model let it pass. Those are the wrong labels in your dataset.

## From Rust {#api}

```rust
use document_svg::labelled::{collect, scenes};

let set = scenes(&plan, &plan_sha256, &drawing, |made| save(made))?;
let dataset = collect(&pictures, &pictures_sha256, &answers)?;
```

There is no MCP tool. `docsvg labelled schema NAME` prints the JSON Schemas.

## Not verified {#unverified}

This was tested with a made-up tray, pictures drawn by the test and made-up inspections. No image model and no inspecting model was used.

- How closely an image model keeps to the masks.
- How well a model inspects. Measure it with `agreement` before you rely on it.
- Whether a robot learns better from such pictures.

## Pitfalls {#pitfalls}

> [!WARNING]
> **The mask is what the drawing says, not what the picture shows.** An object a few pixels off still passes an inspector. Do not use the masks where exact edges matter without checking them.

> [!WARNING]
> **Check the terms of the image model.** Some forbid training on its pictures. Images without `terms` are listed in `without_terms`.

> [!WARNING]
> **Changed layouts are not checked.** Parts can overlap or hang in the air. The scenes are for recognizing things, not for planning motion.

## Related pages {#related}

- [Spatial conditions](conditions.md): the outline, the masks and the protected layer.
- [Counterexample scenarios](counterexample.md): varying a scene to find where a controller fails.
- [Compare models](model-comparison.md): what several models said about one document.
