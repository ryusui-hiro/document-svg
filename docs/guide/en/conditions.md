# Layouts as conditions for image generation

`docsvg condition` turns an SVG layout into the pictures an image generation model takes as spatial conditions, and puts exact text and logos back on what the model draws.

Lay out a page in SVG: the product in the centre, the heading top left, room for the price bottom right. `condition export` draws chosen elements as an outline, a binary mask and an ID mask with one value per element or named rectangle, plus the protected text and logos as a foreground layer, and records in `manifest.json` how every pixel maps back to the page. Generate several backgrounds with any model you like, then `condition composite` lays the protected foreground over each one at its own resolution.

## Before you begin {#before}

- `docsvg` on your `PATH`. See [Installation](installation.md#cli).
- A still SVG page whose parts have `id`s: the product, the heading, the price, the logo. Scripts, animation and references to other files are refused, as for PNG output.
- An image generation model and the code that calls it. docsvg calls no model and fetches nothing.

## Export conditions from a layout {#export}

```bash
docsvg condition export layout.svg --output cond \
  --select heading,product \
  --region price-space=640,470,220,140 \
  --protect price,logo \
  --size 1024x768
```

```text
wrote 3 region(s) at 1024 x 768 to cond
```

The folder holds five files:

| File | What it is |
|---|---|
| `outline.png` | 8-bit gray: 255 on the edges of the selected elements and regions, 0 elsewhere. |
| `mask.png` | 8-bit gray: 255 where any selected element or region is, 0 elsewhere. |
| `id-mask.png` | 8-bit gray: 0 for background, otherwise the value of the region the pixel belongs to. |
| `foreground.png` | RGBA with straight alpha: only the `--protect` elements, drawn as on the page. |
| `manifest.json` | Size, source `viewBox` and SHA-256, crop, padding, fit, the matrix from page units to pixels and back, the region table, protected texts, warnings. |

`--select` gives the elements, by id, that become regions; their values follow the order you give, from 1. `--region name=x,y,width,height` adds a rectangle in `viewBox` units that counts as a region whatever is painted there, which is how you keep room for a price that is not drawn yet. Without `--select` and `--region`, the whole page is one region.

The manifest's table says what each value means:

```json
"regions": [
  {"value": 1, "id": "heading", "kind": "element", "pixels": 36900, "visible_pixels": 36900, "bbox_pixels": [51, 51, 410, 90]},
  {"value": 2, "id": "product", "kind": "element", "pixels": 60289, "visible_pixels": 60289, "bbox_pixels": [371, 243, 282, 282]},
  {"value": 3, "id": "price-space", "kind": "rect", "rect": {"x": 640.0, "y": 470.0, "width": 220.0, "height": 140.0}, "pixels": 50478, "visible_pixels": 50478, "bbox_pixels": [691, 538, 282, 179]}
]
```

## How pixels map to the page {#coordinates}

`page_to_pixel` is `[a, b, c, d, e, f]`: the page point (x, y), in the SVG root's user units, lands on pixel (a·x + c·y + e, b·x + d·y + f), as an SVG `matrix()` reads. `pixel_to_page` goes back. Every element is drawn by the same renderer as PNG output, with its own and its groups' transforms, clips, masks and opacity, so a rotated, nested or clipped element lands in the masks exactly where it is drawn.

| Option | What it does |
|---|---|
| `--size WxH` | The pictures' size in pixels, up to 8,192 a side. |
| `--fit contain` | Default. The page keeps its proportions and is centred; the bars around it are background. |
| `--fit cover` | The page fills the frame and the parts beyond it are cut off. |
| `--fit stretch` | The page is stretched to the frame, distorting it. |
| `--crop x,y,w,h` | Draw only this part of the page, in `viewBox` units. |
| `--padding N` | Add N `viewBox` units around the page or the crop on every side. |
| `--threshold N` | The opacity (1 to 255, default 128) from which a pixel counts as covered. |

`frame.content_pixels` is where the drawn part of the page lands. Pixels outside it are background in every picture, so a letterbox never holds stray content.

## What the masks mean and do not mean {#semantics}

- A region is where its element is painted with at least the threshold's opacity. A transparent element, the hole in a shape and a fully transparent part of a picture are not in the mask. An element that covers nothing gets a warning.
- Unselected elements are left out, even when they are painted over a selected one. Selected elements are stacked in the order the page paints them, after any rectangles; where two overlap, the later one's value wins, and `visible_pixels` says how much of each is left.
- ID mask values are indices into the region table, not class labels. A model that wants its own classes or a colour palette gets them from its adapter, which maps `id` to the model's convention.
- No depth, pose or surface normals are made: an SVG's lines do not hold them.

## Put protected text and logos back {#composite}

```bash
docsvg condition composite generated.png --conditions cond --output final.png
```

`composite` draws the `--protect` elements again from the SVG at the generated picture's resolution and lays them on top, so the price and the logo are exact and sharp at any size. A fully opaque protected pixel replaces the generated pixel; anti-aliased edges are blended. The SVG must be the one the conditions came from: its SHA-256 is checked. `--svg FILE` gives its path when it moved.

A picture with the conditions' proportions is scaled to them. For any other proportions, say how the layout sits on it:

| `--fit` | The layout on the generated picture |
|---|---|
| `contain` | Letterboxed: scaled to fit and centred; the generated pixels around it stay. |
| `cover` | Cropped: scaled to cover and centred; protected elements that fall outside are cut off and named in the warnings. |
| `stretch` | Distorted to fill the picture exactly. |

The report (`--json`) gives the matrices it used, where each protected element landed, whether it was cut off, the texts the protected elements write, and `unresolved_fonts` and `unresolved_images`: text drawn without the font it asks for, and pictures that were not drawn because they point to another file or could not be decoded. `export` lists the same in `manifest.json`.

## Several styles from one layout (Rust) {#providers}

In Rust, `document_svg::condition::provider` is the contract a model adapter implements. The adapter declares what it needs, docsvg converts and checks the pictures at the boundary, and `generate_candidates` asks for one picture per style and composites each:

```rust
use document_svg::condition::provider::{
    ConditionKind, ConditionProvider, ProviderRequirements, StyleRequest, generate_candidates,
};
use document_svg::condition::{ConditionOptions, export};

struct MyModel;

impl ConditionProvider for MyModel {
    fn name(&self) -> &str { "my-model" }
    fn requirements(&self) -> ProviderRequirements {
        ProviderRequirements {
            conditions: vec![ConditionKind::Outline, ConditionKind::Mask],
            size_multiple: 64,
            ..ProviderRequirements::default()
        }
    }
    fn generate(&mut self, request: &StyleRequest<'_>) -> Result<image::RgbaImage, String> {
        // Call your model with request.style and request.conditions here.
        Ok(image::RgbaImage::new(request.width, request.height))
    }
}

let svg = std::fs::read("layout.svg")?;
let options = ConditionOptions {
    select: vec!["product".into()],
    protect: vec!["price".into(), "logo".into()],
    width: 1024,
    height: 768,
    ..ConditionOptions::default()
};
let set = export(&svg, &options, Some("layout.svg"))?;
let styles = ["warm studio light", "marble and gold", "forest morning"].map(String::from);
let candidates = generate_candidates(&svg, &set, &mut MyModel, &styles, None)?;
```

`ProviderRequirements` declares the pictures, a size multiple, a pixel limit, each mask's channels (gray, RGB or RGBA) and its set and unset values, and how the model resizes conditions. `prepare` and `validate` refuse, with the pixel and the reason, a mask with anything but its two values (an anti-aliased or blended edge), channels that disagree, a transparent alpha, an ID mask value no region has, a size that is not a multiple, and a model that would resize masks with blending. The adapter owns the API, the credentials, the prompts and where pictures are kept. When you compare models on real generations, measure how well each follows the layout, whether the protected elements survive, how often people pick its candidates and what it costs as four separate numbers; docsvg's reports cover only where the protected elements landed.

## Use it from an AI agent {#mcp}

`docsvg mcp` offers `condition_export` and `condition_composite` with the same options. `condition_export` writes the folder and returns the outline as an image and the manifest as JSON. See [SVG for AI prompts](ai.md) for the other tools.

## Pitfalls {#pitfalls}

> [!WARNING]
> **The conditions are not a promise.** How closely a generated picture follows the outline and masks depends on the model, its weights and its settings. Check the layout in each candidate; docsvg only guarantees that the conditions and the composite are where the page says.

> [!WARNING]
> **Resize masks nearest-neighbour only.** Blending a mask's edge creates values that are neither inside nor outside, and an ID mask value between two regions names neither. Export at the size the model takes instead of resizing.

> [!WARNING]
> **A missing font changes the protected text.** Text whose font is not installed is drawn with a fallback font, or not at all, and is listed in `unresolved_fonts`. Install the font or convert the text to paths before you rely on the composite.

> [!WARNING]
> **Selections are by unique id.** An element inside `<defs>`, a `<symbol>` or a `<text>` is not drawn on its own and is refused; select the `<use>` or the whole `<text>`. An id used twice is refused too.

## Related pages {#related}

- [Make labelled pictures for a robot from a drawing](labelled-images.md): scenes, masks and inspected pictures for training.
- [SVG for AI prompts](ai.md): `check`, `render_svg` and the other tools for SVG a model writes.
- [Command line](cli.md): every other command and option.
- [Images to SVG](images.md): the other direction, from a picture to SVG paths.
- [Rust](rust.md): the library the provider contract belongs to.
