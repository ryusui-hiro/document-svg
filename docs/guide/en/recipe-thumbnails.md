# Thumbnails for a document list

A list or grid of documents looks better with a picture of each one's first page. This recipe makes those thumbnails as SVG, together with the size each one will take on screen, so the list can be laid out before any image has loaded and does not jump while they arrive.

## The script {#code}

```bash
python -m pip install document-svg
```

```python
# thumbnails.py — first-page thumbnails and their sizes for a document list
import json
from pathlib import Path

from document_svg import preview, transform

THUMB_WIDTH = 160    # CSS pixels in the list


def thumbnail(path: Path) -> dict:
    # max_pages is a ceiling, not "first N pages": a longer document is rejected,
    # so set it to the longest document you accept and keep page 1.
    result = preview(path, max_pages=500, max_total_svg_bytes=128 * 1024 * 1024, jobs=4)
    first = result["pages"][0]
    svg = transform(first["svg"], minify=True, precision=1, remove_metadata=True)
    return {
        "svg": svg,
        "width": THUMB_WIDTH,
        "height": round(THUMB_WIDTH * first["height_points"] / first["width_points"]),
        "pages": result["page_count"],
        "version": result["version"],
    }


out = Path("thumbs")
out.mkdir(exist_ok=True)
index = {}
for path in sorted(Path("documents").iterdir()):
    thumb = thumbnail(path)
    (out / f"{path.name}.svg").write_text(thumb.pop("svg"), encoding="utf-8")
    index[path.name] = thumb
(out / "index.json").write_text(json.dumps(index, indent=2), encoding="utf-8")
print(json.dumps(index, indent=2))
```

- `width_points` and `height_points` are the first page's size in points. Only their ratio matters here: it turns the fixed width of 160 pixels into the right height for a portrait page, a landscape sheet or a 16:9 slide.
- `transform()` makes the thumbnail smaller: no spaces, one decimal place in coordinates, no metadata. A thumbnail does not need more.
- `version` is kept so you can make the thumbnails again when document-svg is upgraded.

## What you get {#output}

For a folder with a Word file, a US Letter PDF, a slide deck and a landscape workbook, `thumbs/index.json` is:

```json
{
  "sample.docx": {"width": 160, "height": 226, "pages": 2, "version": "2.1.0"},
  "sample.pdf":  {"width": 160, "height": 207, "pages": 2, "version": "2.1.0"},
  "sample.pptx": {"width": 160, "height": 90,  "pages": 2, "version": "2.1.0"},
  "sample.xlsx": {"width": 160, "height": 113, "pages": 4, "version": "2.1.0"}
}
```

`transform()` took the first pages from 30.9, 13.7, 4.3 and 97.5 KB to 25.2, 12.2, 3.5 and 78.6 KB.

## Lay out the list {#layout}

Give every `<img>` its `width` and `height`. The browser reserves that space at once, and the SVG, which has a `viewBox`, scales to fill it:

```html
<!-- list.html, a Jinja template; thumbs is the dict from index.json -->
<ul class="documents">
  {% for name, thumb in thumbs.items() %}
  <li>
    <img src="/thumbs/{{ name }}.svg" width="{{ thumb.width }}" height="{{ thumb.height }}"
         alt="" loading="lazy" decoding="async">
    <span>{{ name }} · {{ thumb.pages }} pages</span>
  </li>
  {% endfor %}
</ul>
```

For a grid of equal cells, put the image in a fixed box instead and let it fit inside:

```css
.documents img { width: 160px; height: 226px; object-fit: contain; background: #f4f4f5; }
```

In React or another framework, pass the same numbers: `<img src={url} width={thumb.width} height={thumb.height} alt="" loading="lazy" />`. When the SVG text comes from an API rather than a URL, show it through a Blob URL as in [Showing pages in a web page](web.md#server).

## Pitfalls {#pitfalls}

- **`max_pages=1` does not mean "only the first page".** It is a safety limit, and a document with more pages fails: `safety limit exceeded: PDF contains 2 pages; maximum is 1`. Set it to the longest document you accept and use `pages[0]`.
- **The whole document is converted.** There is no option to convert page 1 alone, so a thumbnail of a 300-page PDF costs a full conversion. Make thumbnails once, when the document arrives, and keep them. If you already convert documents in a [job queue](recipe-queue.md), use its `page-0001.svg` and the page size in its `conversion.json` instead of converting again.
- **Points are not pixels.** A point is 1/72 inch and a CSS pixel 1/96 inch, so a 612-point-wide page is 816 pixels wide at full size. Use the ratio, as above, rather than the numbers themselves.
- **Detailed pages stay detailed.** A thumbnail SVG still holds every line of the page, so a dense spreadsheet page stays tens of kilobytes. If you need small files of a fixed size, render PNG with `reverse(svg_path, "thumb.png")`. It renders the page at its full size at 96 pixels per inch (1123 × 794 for a landscape A4 page), so scale the PNG down with an image library afterwards.
- **Use `loading="lazy"`.** A list of a hundred documents then fetches only the thumbnails on screen.
