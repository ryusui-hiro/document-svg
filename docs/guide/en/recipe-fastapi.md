# FastAPI upload endpoint

This recipe is a FastAPI service that accepts an uploaded PDF, Word, Excel, PowerPoint, draw.io or BPMN file and returns every page as SVG, with its size and warnings. It reads the upload in chunks with a size limit, converts in a fixed thread pool so the event loop stays free, and turns each kind of failure into its own HTTP status.

## Install {#install}

```bash
python -m pip install document-svg fastapi uvicorn python-multipart
```

`python-multipart` is what lets FastAPI read form uploads. Python 3.10 or newer is needed.

## The service {#code}

```python
# app.py
import asyncio
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from fastapi import FastAPI, HTTPException, UploadFile
from document_svg import preview

MAX_UPLOAD = 20 * 1024 * 1024          # bytes accepted from the client
MAX_PAGES = 50
MAX_TOTAL_SVG = 64 * 1024 * 1024       # all returned SVG together
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx", ".drawio", ".bpmn"}

app = FastAPI()
# A fixed pool: at most four conversions at once, whatever the traffic.
# document-svg releases the GIL, so these threads really run in parallel.
pool = ThreadPoolExecutor(max_workers=4, thread_name_prefix="docsvg")


def convert_upload(path: Path) -> dict:
    return preview(
        path,
        max_input_bytes=MAX_UPLOAD,
        max_pages=MAX_PAGES,
        max_total_svg_bytes=MAX_TOTAL_SVG,
    )


def http_error(error: Exception) -> HTTPException:
    message = str(error)
    if isinstance(error, ValueError):
        if message.startswith("safety limit exceeded"):
            return HTTPException(413, message)      # too large, too many pages
        if message.startswith("unsupported input"):
            return HTTPException(415, message)
        return HTTPException(422, message)          # invalid input
    if isinstance(error, RuntimeError):
        return HTTPException(422, message)          # damaged PDF, ZIP or XML
    return HTTPException(500, "conversion failed")  # OSError: our problem, not theirs


@app.post("/preview")
async def preview_upload(file: UploadFile):
    suffix = Path(file.filename or "").suffix.lower()
    if suffix not in ALLOWED:
        raise HTTPException(415, f"expected one of {sorted(ALLOWED)}")

    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / f"upload{suffix}"
        size = 0
        with path.open("wb") as out:
            while chunk := await file.read(1024 * 1024):
                size += len(chunk)
                if size > MAX_UPLOAD:               # stop reading, do not buffer the rest
                    raise HTTPException(413, f"upload is larger than {MAX_UPLOAD} bytes")
                out.write(chunk)

        loop = asyncio.get_running_loop()
        try:
            result = await loop.run_in_executor(pool, convert_upload, path)
        except (ValueError, RuntimeError, OSError) as error:
            raise http_error(error) from error

    return {
        "version": result["version"],
        "source_format": result["source_format"],
        "needs_review": result["needs_review"],
        "warnings": result["warnings"],
        "pages": [
            {
                "number": p["number"],
                "width_points": p["width_points"],
                "height_points": p["height_points"],
                "warnings": p["warnings"],
                "svg": p["svg"],
            }
            for p in result["pages"]
        ],
    }
```

What each part does:

- The upload is saved as `upload.pdf` (or `.docx`, …) in a fresh temporary folder. The name the client sent is never used as a path, and the folder is removed even when the conversion fails.
- `preview()` is given the same byte limit as the upload, plus a page limit and a limit on the SVG it returns, which keeps ordinary requests small. They do not cap memory while a file is read, so set a memory limit on the process or container too.
- `run_in_executor(pool, …)` hands the conversion to one of four threads and frees the event loop for other requests.
- `http_error()` looks at the exception type and the start of the message, which are stable, rather than the rest of the message, which can change between versions.

## Run it {#run}

```bash
uvicorn app:app --port 8000
curl -F file=@slides.pptx http://localhost:8000/preview
```

## What you get back {#output}

For a two-slide PowerPoint file (the SVG text is shortened here):

```json
{
  "version": "2.1.0",
  "source_format": "pptx",
  "needs_review": false,
  "warnings": [],
  "pages": [
    {"number": 1, "width_points": 720.0, "height_points": 405.0, "warnings": [],
     "svg": "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" …"},
    {"number": 2, "width_points": 720.0, "height_points": 405.0, "warnings": [], "svg": "…"}
  ]
}
```

And for files it cannot use:

| Upload | Status | `detail` |
|---|---|---|
| `notes.txt` | 415 | `expected one of ['.bpmn', '.docx', '.drawio', '.pdf', '.pptx', '.xlsx']` |
| A text file renamed `broken.pdf` | 422 | `PDF error: couldn't parse input: invalid file header` |
| A ZIP renamed `empty.docx` | 422 | `invalid input: DOCX is missing word/document.xml` |
| A 25 MB file | 413 | `upload is larger than 20971520 bytes` |
| A 60-page PDF | 413 | `safety limit exceeded: PDF contains 60 pages; maximum is 50` |

## Show the pages {#show}

In the browser, turn each `svg` into a Blob URL and give it to an `<img>`, with `width` and `height` from the page size so the layout does not jump. The [Showing pages in a web page](web.md#server) guide has the code. Do not put the SVG text into `innerHTML`.

## Pitfalls {#pitfalls}

- **FastAPI reads the whole form before your function runs.** Starlette stores the upload in a spooled temporary file first, so the loop above stops you from writing more than 20 MB to disk, but the client has already sent it. Also limit the body size in front of the app, for example `client_max_body_size 20m;` in nginx.
- **Do not call `preview()` directly in an `async def` endpoint.** It would stop every other request until it finished. Writing the endpoint as a plain `def` works too, but then FastAPI runs it in its shared pool of 40 threads, which allows 40 conversions at once. Your own pool sets the number.
- **Size the pool for your machine.** One conversion uses about one core, and `jobs` adds threads for PDF pages. Four workers with `jobs=1` suit a four-core machine.
- **A conversion cannot be cancelled.** If the client disconnects, the thread finishes its work anyway. The input and page limits are what bound the time a request can take.
- **Large documents make large responses.** Fifty detailed pages can be tens of megabytes of JSON. For long documents, convert in the background and serve pages one at a time, as in the [job queue recipe](recipe-queue.md).
- **Keep the extension the client sent.** For PDF and Office files the extension decides how the file is read, so the saved copy keeps it. A file with the wrong extension, such as a PDF uploaded as `report.docx`, is not read as a PDF: it fails with 422 (`ZIP error: invalid Zip archive: Could not find EOCD`), which is the right answer to give.
