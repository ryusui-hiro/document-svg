# Flask upload endpoint

The [FastAPI recipe](recipe-fastapi.md) in Flask, for an app that already runs on a WSGI server. Flask handles each request in its own thread, and document-svg releases the GIL while it converts, so the endpoint can call `preview()` directly.

## Install {#install}

```bash
python -m pip install document-svg flask
```

## The endpoint {#code}

```python
# app.py
import tempfile
from pathlib import Path

from flask import Flask, jsonify, request
from document_svg import preview

app = Flask(__name__)
app.config["MAX_CONTENT_LENGTH"] = 20 * 1024 * 1024   # Flask answers 413 above this
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx"}


@app.post("/preview")
def preview_upload():
    upload = request.files.get("file")
    suffix = Path(upload.filename or "").suffix.lower() if upload else ""
    if suffix not in ALLOWED:
        return jsonify(error="Upload a PDF, Word, Excel or PowerPoint file."), 415

    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / f"upload{suffix}"
        upload.save(path)
        try:
            result = preview(path, max_input_bytes=app.config["MAX_CONTENT_LENGTH"],
                             max_pages=50, max_total_svg_bytes=64 * 1024 * 1024)
        except ValueError as error:
            status = 413 if str(error).startswith("safety limit exceeded") else 422
            return jsonify(error=str(error)), status
        except RuntimeError as error:
            return jsonify(error=str(error)), 422

    return jsonify(
        needs_review=result["needs_review"],
        pages=[{"number": p["number"], "svg": p["svg"], "warnings": p["warnings"]} for p in result["pages"]],
    )
```

`MAX_CONTENT_LENGTH` makes Flask answer 413 as soon as the view reads a larger request, before anything is saved. The same number serves as `max_input_bytes`.

## Run it {#run}

```bash
flask --app app run --port 8000
curl -F file=@report.pdf http://localhost:8000/preview
```

For a two-page PDF the response is `{"needs_review": false, "pages": [{"number": 1, "svg": "<?xml …", "warnings": []}, {"number": 2, …}]}`. A damaged PDF gives 422 with `{"error": "PDF error: couldn't parse input: invalid file header"}`, and a 25 MB upload gives Flask's own 413 page.

## In production {#production}

Run it with a fixed number of threads, which is then the most conversions at once:

```bash
python -m pip install gunicorn
gunicorn --workers 2 --threads 4 app:app
```

Two processes with four threads each convert up to eight files at once. Size that to your cores and memory, as the [FastAPI recipe](recipe-fastapi.md#pitfalls) explains.

## Django {#django}

The same view works in Django with `request.FILES["file"]`: write its `chunks()` to the temporary file, call `preview()` and return a `JsonResponse`. Django keeps uploads above `FILE_UPLOAD_MAX_MEMORY_SIZE` in a temporary file but sets no upper limit on file size, so check `upload.size` yourself and pass the same number as `max_input_bytes`.

## Pitfalls {#pitfalls}

- **The development server is not for production.** `flask run` is fine for trying the endpoint; use gunicorn, uWSGI or Waitress behind a proxy.
- **Without `MAX_CONTENT_LENGTH` there is no limit.** Flask then accepts an upload of any size and stores it before your view runs.
- **Gevent and eventlet workers do not help.** A conversion is native code, not I/O a green thread can yield on. Use threads.
