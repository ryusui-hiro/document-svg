# Serverless functions

An AWS Lambda function that converts each document uploaded to an S3 bucket and writes its pages, with the report, to a second bucket. The same code runs in any function platform that gives you a Python runtime on Linux and a writable `/tmp`. The end of the page covers Cloud Run, which runs the container from the [Docker recipe](recipe-docker.md).

## The function {#code}

```python
# handler.py — an S3 "object created" trigger that writes each page back to S3
import os
import tempfile
import urllib.parse
from pathlib import Path

import boto3
from document_svg import convert   # loaded once per container, during the cold start

s3 = boto3.client("s3")
PAGES_BUCKET = os.environ["PAGES_BUCKET"]
ALLOWED = {".pdf", ".docx", ".xlsx", ".pptx", ".drawio", ".bpmn"}


def handler(event, context):
    results = []
    for record in event["Records"]:
        bucket = record["s3"]["bucket"]["name"]
        key = urllib.parse.unquote_plus(record["s3"]["object"]["key"])
        suffix = Path(key).suffix.lower()
        if suffix not in ALLOWED:
            results.append({"key": key, "skipped": "unsupported type"})
            continue

        # /tmp is the only writable folder, and it survives between warm invocations:
        # a TemporaryDirectory is removed again even when the conversion fails.
        with tempfile.TemporaryDirectory(dir="/tmp") as folder:
            source = Path(folder) / f"source{suffix}"
            s3.download_file(bucket, key, str(source))
            out = Path(folder) / "pages"
            try:
                report = convert(source, out, jobs=os.cpu_count() or 1,
                                 max_input_bytes=200 * 1024 * 1024, max_pages=500)
            except (ValueError, RuntimeError) as error:
                # A bad or oversized file will fail the same way on every retry: record it.
                results.append({"key": key, "error": str(error)})
                continue
            prefix = f"{key}.pages"
            for page in report["pages"]:
                s3.upload_file(str(out / page["svg"]), PAGES_BUCKET, f"{prefix}/{page['svg']}",
                               ExtraArgs={"ContentType": "image/svg+xml"})
            s3.upload_file(str(out / "conversion.json"), PAGES_BUCKET, f"{prefix}/conversion.json",
                           ExtraArgs={"ContentType": "application/json"})
        results.append({"key": key, "pages": report["page_count"], "version": report["version"]})
    return results
```

## Package it {#package}

Lambda runs Linux, so install the Linux wheel into the package, whatever machine you build on. Pick the architecture of the function:

```bash
python -m pip install --platform manylinux_2_28_x86_64 --only-binary=:all: \
  --python-version 3.12 --implementation cp --target package document-svg
cp handler.py package/
cd package && zip -qr ../function.zip . && cd ..
```

For an Arm (Graviton) function, use `manylinux_2_28_aarch64`. The zip is about 13 MB and unpacks to about 30 MB, well inside Lambda's limits. `boto3` is part of the Lambda Python runtime and does not need to be packaged.

Configure the function with:

| Setting | Value |
|---|---|
| Runtime | `python3.12` or newer |
| Handler | `handler.handler` |
| Environment | `PAGES_BUCKET` = the bucket for the pages |
| Memory | 2048 MB or more for documents of hundreds of pages; CPU grows with memory |
| Timeout | Long enough for your largest document, for example 5 minutes |
| Ephemeral storage (`/tmp`) | At least twice your largest input plus its pages; the default is 512 MB |
| Trigger | S3 "All object create events" on the upload bucket |

## What you get back {#output}

A test event with three uploads, a Word file whose name has a space, a damaged PDF and a text file, returns:

```json
[
  {"key": "inbox/Q3 report.docx", "pages": 2, "version": "2.1.0"},
  {"key": "inbox/broken.pdf", "error": "PDF error: couldn't parse input: invalid file header"},
  {"key": "inbox/notes.txt", "skipped": "unsupported type"}
]
```

and the pages bucket holds:

```text
inbox/Q3 report.docx.pages/conversion.json
inbox/Q3 report.docx.pages/page-0001.svg
inbox/Q3 report.docx.pages/page-0002.svg
```

This was run locally, calling `handler()` with that event against an S3 emulator; it was not deployed to AWS for this guide.

## Cold starts {#cold-start}

- `import document_svg` at the top of the file, not inside `handler()`. The module is then loaded once, during the cold start, and every warm invocation reuses it. Locally the import takes about 12 ms; on Lambda the first load also reads the module from the package.
- The converter keeps no state between calls, so a warm container converts the next file exactly as a fresh one would.
- If cold starts matter for an interactive feature, keep the function warm with provisioned concurrency, or use the always-on service in the [Docker recipe](recipe-docker.md).

## Pitfalls {#pitfalls}

- **Use a Python 3.12 or newer runtime.** Those run on Amazon Linux 2023. The `python3.11` and older runtimes run on Amazon Linux 2, whose glibc 2.26 is too old for the `manylinux_2_28` wheel, and the import fails.
- **Write the pages to a different bucket.** Writing them back to the bucket that triggers the function starts it again for every page. (The handler would skip the `.svg` files, but you pay for each start.)
- **`/tmp` persists between warm invocations.** Anything not removed stays and fills the space. A `TemporaryDirectory` cleans up after every file, including failed ones.
- **S3 keys arrive URL-encoded.** `Q3 report.docx` arrives as `Q3+report.docx`; `unquote_plus()` restores it.
- **Do not raise for a bad file.** S3 invokes the function asynchronously, and Lambda retries a failed invocation twice. A damaged file fails the same way every time, so the handler records the error and carries on. Let real infrastructure errors (S3 unavailable) raise, so they are retried.
- **Do not return pages from an API Gateway function.** A synchronous Lambda response is limited to 6 MB, which a few detailed pages exceed. Store the pages, as here, and return their location.

## Cloud Run {#cloud-run}

Cloud Run runs the container from the [Docker recipe](recipe-docker.md) as it is:

```bash
gcloud run deploy docsvg-preview --source . --memory 2Gi --cpu 2 --concurrency 4 --timeout 300
```

- `--concurrency 4` matches the four-thread pool in the FastAPI app, so Cloud Run starts another instance rather than queueing a fifth conversion inside one.
- The container's file system is held in memory, so the temporary upload counts against `--memory`. `preview()` writes nothing else, which is why the web recipes use it rather than `convert()`.
- With the default request-based billing, an instance is only guaranteed CPU while it handles a request. Do conversions inside the request, as the recipes do, or use the [job queue recipe](recipe-queue.md) for work that should continue after the response.
