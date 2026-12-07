# Images to SVG

docsvg redraws PNG, JPEG, BMP, GIF, WebP and TIFF images as SVG paths that stay sharp at any zoom.

It splits the image into a few gray levels and traces the outline of each one with smooth curves. The result can be recoloured and edited as shapes, and is often smaller than the picture for line art. Color is not kept.

![A Codex-generated illustration traced into 8 gray levels](https://ryusui-hiro.github.io/document-svg/assets/samples/raster-tones/page-0001.svg)

## Before you begin {#before}

- docsvg or one of the packages installed. See [Installation](installation.md).
- An image file. Logos, scans and line art trace best.

## Trace an image {#trace}

<!-- tabs -->
### Command line

```bash
docsvg sketch.png --output out/sketch
```

### Python

```python
from document_svg import convert
convert("sketch.png", "out/sketch", raster_tones=4)
```

### Node.js

```javascript
await convert('sketch.png', 'out/sketch', { rasterTones: 4 })
```
<!-- /tabs -->

A black-and-white image (only two colors) is traced pixel for pixel, as exact rectangles. Every other image goes through the tone tracer described below.

## Choose the number of gray levels {#tones}

`--raster-tones N` (1 to 16, default 8) sets how many gray levels the image keeps, black included.

| Levels | Good for | Typical size |
|---|---|---|
| `1` | Logos, signatures, stamps, scanned text, line art: one black outline around what is darker than mid-gray | Smallest |
| `2`–`4` | Comics, diagrams with a few flat tones, posters | Small |
| `8` | Illustrations, shaded drawings, photos of documents | Medium |
| `12`–`16` | Smooth shading where banding would show | Largest |

Each level is one stacked layer, so the file grows roughly with the number of levels.

## Choose how closely it follows the image {#fidelity}

`--raster-fidelity high` keeps every speck and fits outlines more than twice as tightly on a finer grid. It is about 1–2 dB closer to the source, in a file about two thirds larger. The default, `standard`, drops specks too small to see and is the better choice for the web.

```bash
docsvg scan.png --output out/scan --raster-tones 8 --raster-fidelity high
```

## Make the files smaller {#size}

A traced image with many levels can be a few megabytes of path data. Three ways to shrink it, from biggest to smallest effect:

1. Fewer levels: `--raster-tones 4` instead of 8.
2. Compression: `--svgz` writes `page-0001.svgz`, about a third of the size. Browsers show SVGZ when the server sends it with `Content-Encoding: gzip`; `docsvg transform page-0001.svgz --output page-0001.svg` gives the plain SVG back.
3. Rounding: the path data already uses whole numbers on a quarter-pixel grid, so `transform --precision` changes little here.

## Recolour a traced image {#recolour}

The layers are flat grays, so one command turns a traced logo into any single colour:

```bash
docsvg logo.png --output out/logo --raster-tones 1
docsvg transform out/logo/page-0001.svg --output logo-brand.svg --monochrome "#3454d1" --responsive
```

## Images you already hold in memory (Rust) {#tiles}

The Rust function `vectorize::vectorize_tones_with_options` traces grayscale pixels without a file, with four extra controls:

| Option | What it does |
|---|---|
| `thresholds: Some(vec![96.0, 160.0])` | You choose the gray values where one level ends and the next begins, instead of fitting them to the image. Use the same values for every image (or tile) that must match. |
| `tile: Some(TraceTile::new(x, y, w, h))` | Trace one tile of a larger image. The tracer reads a margin around the tile, so neighbouring tiles meet without a seam. |
| `uniform_units: true` | Write every path on the same grid and in the same form, so a program reading the paths never has to handle two coordinate units. |
| `measure_accuracy: true` | Return how closely the outlines follow the image: the share of pixels drawn in the wrong level, and per level the overlap (IoU). |

See [Rust](rust.md#vectorize) for a complete example.

## What to expect {#expect}

- Outlines are smooth curves, not pixel steps, so edges look clean when zoomed. Very fine noise and halftone dots may be merged or dropped at standard fidelity.
- Color photos come out as grayscale. For a color picture that must look exactly the same, keep the original image; an SVG can embed it with `<image>`.
- The conversion report counts the layers and paths as nodes. A trace that would exceed the vector budget falls back to fewer levels and says so in its warnings.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Color is not kept.** Color photos come out as grayscale. Keep the original image when the colors matter; an SVG can embed it with `<image>`.

> [!WARNING]
> **More levels mean larger files.** Each level is one stacked layer. Use fewer levels or `--svgz` before anything else, as in [Make the files smaller](#size).

> [!WARNING]
> **Fine detail can be merged or dropped.** At standard fidelity, very fine noise and halftone dots may disappear. Use `--raster-fidelity high` to keep them.

> [!WARNING]
> **A trace can fall back to fewer levels.** A trace that would exceed the vector budget uses fewer levels and says so in its warnings.

## Related pages {#related}

- [Command line](cli.md#transform): Recolour, shrink and compress the traced SVG.
- [Rust](rust.md#vectorize): Trace grayscale pixels you already hold in memory.
- [Reading conversion reports](reports.md): Where the fallback and other warnings appear.
- [Samples](https://ryusui-hiro.github.io/document-svg/samples.html): Traced images next to every other format.
