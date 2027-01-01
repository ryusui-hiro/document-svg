# Python

The `document-svg` package runs the same converter as the command line inside your Python process.

It needs no server, and it releases the GIL while it converts, so other threads keep running. This guide shows the four functions, then complete examples for a batch job, a notebook, a web service and error handling.

## Before you begin {#before}

- Python 3.10 or newer on Windows, macOS or Linux (x64 or Arm64).
- The package installed in the environment that runs your code. [Installation](installation.md#python) covers virtual environments and uv.

```bash
python -m pip install document-svg
```

## Quick example {#quick}

```python
from document_svg import preview

result = preview("report.pdf")
print(result["page_count"], "pages")
svg_text = result["pages"][0]["svg"]   # the first page, as SVG text
```

## The four functions {#functions}

```python
from document_svg import convert, preview, reverse, transform
```

| Function | What it does | Returns |
|---|---|---|
| `preview(path, **options)` | Converts a file and returns every page as SVG text. Writes nothing to disk. | `PreviewReport` (a dict) |
| `convert(path, folder, **options)` | Converts a file and writes `page-NNNN.svg` and `conversion.json` to a new or empty folder. | `ConversionReport` (a dict) |
| `reverse(svg_or_folder, path, *, max_input_bytes=None, max_pages=None)` | Packages SVG pages as PPTX, DOCX, XLSX, PDF, draw.io, DXF, PNG and other formats; the extension of `path` chooses. | `ReverseReport` (a dict) |
| `transform(svg, **options)` | Minifies, rounds, recolours or makes an SVG responsive. | `str` for `str` input, `bytes` for `bytes` input |

Paths can be `str` or `pathlib.Path`. Every option is keyword-only. The reports are plain dictionaries with the same fields as `conversion.json`, typed as `TypedDict`s, so editors and type checkers know their keys. `document_svg.__version__` holds the installed version.

## preview(): pages in memory {#preview}

```python
from document_svg import preview

result = preview("quarterly-report.xlsx", max_pages=50)

print(result["source_format"], result["page_count"], "pages")
for page in result["pages"]:
    size = f'{page["width_points"]:.0f}×{page["height_points"]:.0f} pt'
    print(page["number"], size, page["warnings"])

svg_text = result["pages"][0]["svg"]   # complete SVG markup, a str
```

`preview()` is the right choice for apps: an API that returns pages, a desktop tool that shows them, a test that checks them. Two extra options bound the memory it may use for the returned SVG: `max_svg_bytes` for one page (default 64 MiB) and `max_total_svg_bytes` for all pages (default 256 MiB).

> [!TIP]
> `result["needs_review"]` is `True` when the document or any page has a warning. Use it to flag a result for a person instead of showing it as exact.

## convert(): pages on disk {#convert}

```python
from pathlib import Path
from document_svg import convert

out = Path("preview/report")
report = convert("report.pdf", out, jobs=4)

for page in report["pages"]:
    print(out / page["svg"])          # preview/report/page-0001.svg …
```

- The folder must be new or empty. Existing files are never overwritten; a non-empty folder raises `ValueError` before anything is written.
- `jobs=4` converts four PDF pages at once. Other formats are converted page by page, so `jobs` makes no difference for them.
- `svgz=True` writes `page-NNNN.svgz` instead: the same SVG, gzip-compressed.

## Options {#options}

`preview()` and `convert()` take the same options. The defaults are safe for files you did not make.

| Option | Default | What it does |
|---|---|---|
| `jobs` | `1` | PDF pages converted at once. |
| `max_pages` | `10000` | Most pages, slides or sheets written. |
| `max_input_bytes` | 512 MiB | Largest input file. Lower it for uploads. |
| `max_zip_entry_bytes` | 128 MiB | Largest expanded part inside a PDF or a ZIP-based file. |
| `max_xml_events` | `5000000` | Most XML parser steps per part. |
| `precision` | `5` | Decimal places in coordinates. `2` gives smaller files. |
| `include_metadata` | `True` | `False` leaves the provenance metadata out of each SVG. |
| `outline_embedded_pdf_text` | `False` | Draw the fonts embedded in PDF and Word files as outlines. |
| `embed_drawio_source` | `False` | Keep the draw.io source in each SVG so it can be edited again. |
| `raster_tones` | `8` | Gray levels for traced images, 1–16. |
| `raster_fidelity` | `"standard"` | `"high"` traces images more closely in larger files. |
| `stencil_paths` | `None` | draw.io shape libraries, as a list of paths. |
| `svgz` | `False` | `convert()` only: write gzip-compressed pages. |

## Example: convert a folder in parallel {#batch}

Because conversion releases the GIL, a thread pool converts several files at once on several cores:

```python
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from document_svg import convert

SOURCE = Path("documents")
TARGET = Path("preview")
files = [p for p in SOURCE.rglob("*") if p.suffix.lower() in {".pdf", ".docx", ".xlsx", ".pptx"}]

def run(path: Path):
    # One folder per file, named with its extension (preview/q3/report.pdf/),
    # so report.pdf and report.docx do not share an output folder.
    out = TARGET / path.relative_to(SOURCE)
    return path, convert(path, out)

with ThreadPoolExecutor(max_workers=4) as pool:
    futures = [pool.submit(run, p) for p in files]
    for future in as_completed(futures):
        try:
            path, report = future.result()
        except (ValueError, OSError, RuntimeError) as error:
            print("failed:", error)
            continue
        flagged = [p["number"] for p in report["pages"] if p["warning_count"]]
        print(f"{path}: {report['page_count']} pages", f"check pages {flagged}" if flagged else "")
```

## Example: show pages in Jupyter {#jupyter}

```python
from IPython.display import SVG, display
from document_svg import preview

result = preview("slides.pptx", max_pages=5)
for page in result["pages"]:
    display(SVG(page["svg"]))
```

The pages render inline and stay sharp when you zoom. docsvg never writes scripts or external references into its SVG, so the notebook only draws them.

## Example: an upload preview API with FastAPI {#fastapi}

`preview()` reads from a path, so save the upload to a temporary file first. Lower the limits for files from strangers, and run the conversion in a worker thread so the event loop stays free:

```python
import tempfile
from pathlib import Path

from fastapi import FastAPI, HTTPException, UploadFile
from fastapi.concurrency import run_in_threadpool
from document_svg import preview

app = FastAPI()
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx"}

@app.post("/preview")
async def preview_upload(file: UploadFile):
    suffix = Path(file.filename or "").suffix.lower()
    if suffix not in ALLOWED:
        raise HTTPException(415, "Upload a PDF, Word, Excel or PowerPoint file.")
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / f"upload{suffix}"
        path.write_bytes(await file.read())
        try:
            result = await run_in_threadpool(
                preview, path,
                max_input_bytes=20 * 1024 * 1024,
                max_pages=50,
                max_total_svg_bytes=64 * 1024 * 1024,
            )
        except ValueError as error:          # invalid, unsupported or over a limit
            raise HTTPException(422, str(error))
    return {
        "pages": [{"number": p["number"], "svg": p["svg"], "warnings": p["warnings"]} for p in result["pages"]],
        "needs_review": result["needs_review"],
    }
```

On the page, show each `svg` through an `<img>` with a Blob URL, as in [Showing pages in a web page](web.md). Do not insert the SVG text into your HTML.

## Example: tidy an SVG for a website {#transform}

```python
from pathlib import Path
from document_svg import transform

raw = Path("preview/report/page-0001.svg").read_text(encoding="utf-8")
small = transform(raw, minify=True, precision=2, remove_metadata=True)
Path("site/report.svg").write_text(small, encoding="utf-8")

icon = transform(Path("logo.svg").read_bytes(), monochrome="#111827", responsive=True)  # bytes in, bytes out
```

| Option | What it does |
|---|---|
| `minify=True` | Removes comments and extra spaces. |
| `precision=2` | Rounds coordinates to 2 decimal places (0–12). |
| `remove_metadata=True` | Removes `<metadata>`, `<desc>` and `data-*` attributes. |
| `monochrome="#111827"` | Paints every fill and stroke in one colour. |
| `responsive=True` | Drops the fixed width and height so the SVG fills its container. |
| `clean_paths=True` | Removes zero-length path segments and duplicate closes. |
| `strip_empty_groups=True` | Removes groups that draw nothing. |
| `style_classes=True` | Moves repeated fill, stroke and font attributes into one `<style>` rule each. Renders the same; tools that read attributes rather than CSS lose those styles. |

## Example: SVG pages back to PowerPoint {#reverse}

```python
from document_svg import convert, reverse

convert("contract.pdf", "work/contract")
report = reverse("work/contract", "contract-review.pptx")
print(report["output_format"], report["page_count"], report["warnings"])
```

Each SVG page becomes one slide holding a vector picture of the page, which reviewers can annotate. The original document structure (paragraphs, tables, formulas) is not rebuilt, and the report says so in its warnings.

To get shapes and text boxes that can be edited instead, pass `editable=True` (PPTX, DOCX, XLSX and draw.io only). The report then has an `editable` entry:

```python
report = reverse("work/contract", "contract-editable.pptx", editable=True)
summary = report["editable"]
print(summary["shapes"], summary["text_boxes"], summary["element_pictures"])
print(summary["picture_reasons"])  # what stayed a picture, and why
```

Positions and fonts are approximate, and the original styles and layouts are still not recovered. See [Editable shapes and text](cli.md#reverse-editable).

## Errors {#errors}

| Exception | When | Example message |
|---|---|---|
| `ValueError` | The input is invalid or unsupported, the output folder is not empty, or a safety limit was reached. | `safety limit exceeded: input is 54310 bytes; maximum is 10 bytes` |
| `OSError` | A file could not be read or written. | `I/O error: No such file or directory (os error 2)` |
| `RuntimeError` | Anything else, such as a damaged PDF, ZIP or XML structure. | |

```python
from document_svg import preview

try:
    result = preview(path, max_input_bytes=20 * 1024 * 1024)
except ValueError as error:
    message = str(error)
    if message.startswith("safety limit exceeded"):
        ...  # tell the user the file is too large
    else:
        ...  # not a supported or valid file
except OSError:
    ...  # the file disappeared or cannot be read
```

## Threads, processes and memory {#performance}

- One conversion uses one core, plus `jobs` workers for PDF pages. Several conversions in a thread pool run in parallel.
- Large files are converted page by page, so memory follows the largest page, not the whole file. `largest_page_ir_bytes` in the report shows that page's size.
- For a long-running service, keep `max_input_bytes`, `max_pages` and `max_total_svg_bytes` low enough for your machine, and run conversions in a pool with a fixed size.

## Pitfalls {#pitfalls}

> [!WARNING]
> **The output folder must be new or empty.** `convert()` raises `ValueError` before it writes anything into a folder that has files in it.

> [!WARNING]
> **The package and the module have different names.** You install `document-svg` and import `document_svg`. `No module named 'document_svg'` means the package is in another environment.

> [!WARNING]
> **Never insert SVG text into your HTML.** Show each page through an `<img>`, with a Blob URL for text from `preview()`. See [Showing pages in a web page](web.md#safety).

> [!WARNING]
> **Lower the limits for uploads.** The defaults suit files you trust. For files from strangers, set `max_input_bytes`, `max_pages` and `max_total_svg_bytes` as in the [FastAPI example](#fastapi).

> [!WARNING]
> **`jobs` only speeds up PDFs.** Other formats are converted page by page, so `jobs` makes no difference for them.

## Related pages {#related}

- [Reference: Python](https://ryusui-hiro.github.io/document-svg/reference.html#python): Every function, option and return type.
- [Reading conversion reports](reports.md): The fields of the dictionaries `convert()` and `preview()` return.
- [Showing pages in a web page](web.md): Put the pages on screen safely.
- [Node.js](node.md): The same API for JavaScript and TypeScript.
