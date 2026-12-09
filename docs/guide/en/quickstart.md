# Quickstart

Convert one file, look at what came out, and show the pages in a web page, in about five minutes.

Any PDF, Word, Excel or PowerPoint file works; the examples use a slide deck called `slides.pptx`.

## Before you begin {#before}

- One of the packages [installed](installation.md): the command, Python, Node.js or Rust.
- A document to try, such as `slides.pptx`.

## Convert a file {#convert}

Pick the tab you installed. Each example does the same thing: convert `slides.pptx` and write the pages to the folder `out/slides`.

<!-- tabs -->
### Command line

```bash
docsvg slides.pptx --output out/slides
```

```text
converted PPTX 2 page(s) to out/slides in 5 ms
```

### Python

```python
from document_svg import convert

report = convert("slides.pptx", "out/slides")
print(report["page_count"], "pages")
```

### Node.js

```javascript
const { convert } = require('document-svg')

convert('slides.pptx', 'out/slides').then((report) => {
  console.log(report.pageCount, 'pages')
})
```

### Rust

```rust
use document_svg::{convert_path, ConvertOptions};

fn main() -> document_svg::Result<()> {
    let report = convert_path("slides.pptx", "out/slides", &ConvertOptions::default())?;
    println!("{} pages", report.page_count);
    Ok(())
}
```
<!-- /tabs -->

## Look at the result {#result}

The output folder now holds one SVG per page and a report:

```text
out/slides/
├── page-0001.svg
├── page-0002.svg
└── conversion.json
```

Open a `page-NNNN.svg` file in any browser: it looks like the slide. Each one is an ordinary SVG image: you can put it in an `<img>` tag, a README, a wiki page or a chat message, and it stays sharp at any zoom.

`conversion.json` describes the whole job:

```json
{
  "converter": "document-svg",
  "version": "2.1.0",
  "source_format": "pptx",
  "page_count": 2,
  "pages": [
    {
      "number": 1,
      "svg": "page-0001.svg",
      "width_points": 720.0,
      "height_points": 405.0,
      "warning_count": 0,
      "warnings": []
    }
  ],
  "warnings": []
}
```

The fields that matter most:

| Field | Meaning |
|---|---|
| `page_count` | How many pages were written. |
| `pages[].width_points`, `height_points` | The page size in points (1/72 inch). 720 × 405 is a 16:9 slide. |
| `pages[].warnings` | What could not be drawn exactly on that page, such as an effect that was simplified or a missing font. |
| `warnings` | The same for the document as a whole. |

An empty `warnings` list means document-svg knows of nothing it had to approximate. It does not guarantee a pixel-perfect copy: see [Concepts](concepts.md#warnings).

## Convert without writing files {#preview}

In an app you usually want the SVG text, not files. `preview()` returns every page in memory and leaves nothing on disk:

<!-- tabs -->
### Python

```python
from document_svg import preview

result = preview("slides.pptx")
first_page = result["pages"][0]["svg"]   # the complete SVG as a string
if result["needs_review"]:
    print("Some content was approximated:", result["warnings"])
```

### Node.js

```javascript
const { preview } = require('document-svg')

const result = await preview('slides.pptx')
const firstPage = result.pages[0].svg
if (result.needsReview) console.warn('Some content was approximated', result.warnings)
```
<!-- /tabs -->

`needs_review` (`needsReview` in Node.js) is true when the document or any page has a warning, so an app can mark that page for a person to check.

## Show the pages in a web page {#show}

An SVG page is an image. The safest way to show one is an `<img>` element, which displays the drawing but never runs anything inside it:

```html
<img src="out/slides/page-0001.svg" alt="Slide 1" width="720" height="405">
```

If you have the SVG as text (from `preview()`), turn it into a Blob URL first. The npm package includes a helper for that, which also checks the SVG:

```javascript
import { createSvgPreviewUrl, revokeSvgPreviewUrl } from 'document-svg/preview-ui'

const url = createSvgPreviewUrl(svgText)
img.src = url
// later, when the image is removed:
revokeSvgPreviewUrl(url)
```

[Showing pages in a web page](web.md) covers servers, Electron and converting inside the browser.

## Pitfalls {#pitfalls}

> [!WARNING]
> **The output folder must be new or empty.** Converting into a folder that has files in it fails before anything is written.

> [!WARNING]
> **No warnings does not mean pixel-perfect.** An empty `warnings` list means document-svg knows of nothing it had to approximate. See [Concepts](concepts.md#warnings).

> [!WARNING]
> **Show SVG text through an `<img>`.** Never insert it into your HTML. Turn it into a Blob URL, as in [Show the pages in a web page](#show).

## Related pages {#related}

- [Command line](cli.md): Convert folders of files, use the options, tidy and compress SVGs.
- [Python](python.md): Batch jobs, notebooks, web services and error handling.
- [Node.js](node.md): Upload previews in Express and Electron, with TypeScript.
- [Concepts](concepts.md): What a conversion keeps, what it approximates, and why.
