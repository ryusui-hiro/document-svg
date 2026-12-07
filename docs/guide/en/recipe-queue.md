# Background job queue

A PDF of several hundred pages takes too long for a web request. This recipe puts the conversion on a queue: the web app stores the upload and enqueues a job, and a worker converts it with several threads, stores every page and its report in S3, and skips files it has already converted with the same version of document-svg. It is written for [RQ](https://python-rq.org/) in Python, with the same job for [BullMQ](https://docs.bullmq.io/) in Node.js further down.

## How it fits together {#flow}

1. The web app stores the upload in the `uploads` bucket and enqueues `convert_document("uploads", key)`.
2. A worker downloads the file and computes its SHA-256.
3. If `pages/<sha256>/conversion.json` exists and its `version` is the worker's converter version, the job ends: the pages are already there.
4. Otherwise the worker runs `convert()` with `jobs` set to its cores, uploads `page-NNNN.svg`, then uploads `conversion.json` last.
5. The web app reads `conversion.json` to list the pages, and serves each one as an image.

## Install {#install}

```bash
python -m pip install document-svg rq boto3
```

RQ needs a Redis server. Any S3-compatible store works for the pages.

## The job {#code}

```python
# tasks.py — imported by the web app (to enqueue) and by the worker (to run)
import functools
import hashlib
import json
import os
import tempfile
from pathlib import Path

import boto3
from botocore.exceptions import ClientError
from document_svg import convert, preview

BUCKET = os.environ.get("PAGES_BUCKET", "document-pages")
s3 = boto3.client("s3")


@functools.cache
def converter_version() -> str:
    """The version of the converter in this worker, read from a report.

    document_svg has no __version__; every report carries the version that wrote
    it, so a tiny Mermaid diagram tells us, once per worker process.
    """
    with tempfile.TemporaryDirectory() as folder:
        probe = Path(folder) / "probe.mmd"
        probe.write_text("graph TD; a-->b", encoding="utf-8")
        return preview(probe)["version"]


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def cached_report(prefix: str) -> dict | None:
    try:
        body = s3.get_object(Bucket=BUCKET, Key=f"{prefix}/conversion.json")["Body"].read()
    except ClientError as error:
        if error.response["Error"]["Code"] in ("NoSuchKey", "404"):
            return None
        raise
    return json.loads(body)


def convert_document(source_bucket: str, source_key: str) -> dict:
    """Convert one uploaded document and store its pages next to its report."""
    with tempfile.TemporaryDirectory() as folder:
        suffix = Path(source_key).suffix.lower()
        source = Path(folder) / f"source{suffix}"
        s3.download_file(source_bucket, source_key, str(source))

        prefix = f"pages/{sha256(source)}"
        report = cached_report(prefix)
        if report and report["version"] == converter_version():
            return {"prefix": prefix, "pages": report["page_count"], "cached": True}

        out = Path(folder) / "out"
        report = convert(
            source, out,
            jobs=os.cpu_count() or 1,       # PDF pages in parallel; other formats ignore it
            max_input_bytes=1024 * 1024 * 1024,
            max_pages=5000,
        )
        for page in report["pages"]:
            s3.upload_file(str(out / page["svg"]), BUCKET, f"{prefix}/{page['svg']}",
                           ExtraArgs={"ContentType": "image/svg+xml"})
        # Upload the report last: its presence marks a complete set of pages.
        s3.upload_file(str(out / "conversion.json"), BUCKET, f"{prefix}/conversion.json",
                       ExtraArgs={"ContentType": "application/json"})
        flagged = [p["number"] for p in report["pages"] if p["warning_count"]]
        return {"prefix": prefix, "pages": report["page_count"], "cached": False,
                "version": report["version"], "review_pages": flagged}
```

Enqueue it from the web app:

```python
# in the web app, after the upload is stored in the "uploads" bucket
from redis import Redis
from rq import Queue

from tasks import convert_document

queue = Queue("documents", connection=Redis())
job = queue.enqueue(convert_document, "uploads", "inbox/report.pdf",
                    job_timeout=900, result_ttl=86400, failure_ttl=7 * 86400)
print("queued", job.id)
```

And start a worker on each conversion machine:

```bash
rq worker documents --url redis://localhost:6379
```

## What you get back {#output}

The same 60-page PDF enqueued twice gives two finished jobs. The first converts it, the second finds the pages already stored:

```python
{'prefix': 'pages/1bdde578…', 'pages': 60, 'cached': False, 'version': '2.1.0', 'review_pages': []}
{'prefix': 'pages/1bdde578…', 'pages': 60, 'cached': True}
```

and the bucket holds `pages/1bdde578…/page-0001.svg` to `page-0060.svg` plus `conversion.json`. This was run with RQ 3.0 against an in-memory Redis (`fakeredis`) and an S3 emulator, not against a deployed Redis and S3.

## Caching on the version {#cache}

- **The key is the content, not the name.** The same file uploaded twice, under any name, maps to the same `pages/<sha256>/` folder and is converted once.
- **The report says which version drew the pages.** `conversion.json` keeps `version`, so a worker with a newer document-svg sees that the stored pages came from an older one and converts the file again. A newer version may draw a page better or warn about something new, as [Keeping reports](reports.md#keeping) explains.
- **The worker's version also comes from a report.** The package has no `__version__` attribute, so `converter_version()` converts a one-line Mermaid diagram once per process and reads `version` from that report. It takes a few milliseconds.
- **Options belong in the key too.** If you change `precision`, `raster_tones` or another option that changes the drawing, add it to the prefix, for example `pages/<sha256>-p3/`.

## The same job with BullMQ {#bullmq}

In Node.js the processor does the same steps. Keep it in its own module, so you can test it without Redis:

```bash
npm install document-svg bullmq @aws-sdk/client-s3
```

```javascript
// processor.mjs — the job itself, kept apart from the queue so it can be tested alone
import { createHash } from 'node:crypto'
import { createReadStream } from 'node:fs'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { availableParallelism, tmpdir } from 'node:os'
import path from 'node:path'
import { GetObjectCommand, PutObjectCommand, S3Client } from '@aws-sdk/client-s3'
import { convert, preview } from 'document-svg'

const BUCKET = process.env.PAGES_BUCKET ?? 'document-pages'
// S3_ENDPOINT points at an S3-compatible store such as MinIO; leave it unset for AWS.
const s3 = new S3Client({ endpoint: process.env.S3_ENDPOINT, forcePathStyle: Boolean(process.env.S3_ENDPOINT) })

let version
async function converterVersion() {
  // The package exports no version constant; a report always carries one.
  if (!version) {
    const dir = await mkdtemp(path.join(tmpdir(), 'docsvg-probe-'))
    try {
      await writeFile(path.join(dir, 'probe.mmd'), 'graph TD; a-->b')
      version = (await preview(path.join(dir, 'probe.mmd'))).version
    } finally {
      await rm(dir, { recursive: true, force: true })
    }
  }
  return version
}

async function sha256(file) {
  const hash = createHash('sha256')
  for await (const chunk of createReadStream(file)) hash.update(chunk)
  return hash.digest('hex')
}

async function cachedReport(prefix) {
  try {
    const object = await s3.send(new GetObjectCommand({ Bucket: BUCKET, Key: `${prefix}/conversion.json` }))
    return JSON.parse(await object.Body.transformToString())
  } catch (error) {
    if (error.name === 'NoSuchKey') return null
    throw error
  }
}

export async function convertDocument(job) {
  const { bucket, key } = job.data
  const dir = await mkdtemp(path.join(tmpdir(), 'docsvg-job-'))
  try {
    const source = path.join(dir, 'source' + path.extname(key).toLowerCase())
    const object = await s3.send(new GetObjectCommand({ Bucket: bucket, Key: key }))
    await writeFile(source, object.Body)

    const prefix = `pages/${await sha256(source)}`
    const cached = await cachedReport(prefix)
    if (cached && cached.version === (await converterVersion())) {
      return { prefix, pages: cached.page_count, cached: true }
    }

    const out = path.join(dir, 'out')
    const report = await convert(source, out, {
      jobs: availableParallelism(),
      maxInputBytes: 1024 * 1024 * 1024,
      maxPages: 5000,
    })
    for (const [index, page] of report.pages.entries()) {
      await s3.send(new PutObjectCommand({
        Bucket: BUCKET, Key: `${prefix}/${page.svg}`,
        Body: await readFile(path.join(out, page.svg)), ContentType: 'image/svg+xml',
      }))
      await job.updateProgress(Math.round(((index + 1) / report.pages.length) * 100))
    }
    // conversion.json uses snake_case, like the Python report; upload it last.
    await s3.send(new PutObjectCommand({
      Bucket: BUCKET, Key: `${prefix}/conversion.json`,
      Body: await readFile(path.join(out, 'conversion.json')), ContentType: 'application/json',
    }))
    return {
      prefix, pages: report.pageCount, cached: false, version: report.version,
      reviewPages: report.pages.filter((p) => p.warningCount > 0).map((p) => p.number),
    }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
```

```javascript
// worker.mjs — run with: node worker.mjs
import { Worker } from 'bullmq'
import { convertDocument } from './processor.mjs'

const connection = { host: process.env.REDIS_HOST ?? 'localhost', port: 6379 }
const worker = new Worker('documents', convertDocument, {
  connection,
  concurrency: 2,            // documents at once in this process
  lockDuration: 60_000,      // renewed every 30 s while the job runs
})
worker.on('completed', (job, result) => console.log(job.id, result))
worker.on('failed', (job, error) => console.error(job?.id, error.message))
```

```javascript
// in the web app, after the upload is stored
import { Queue } from 'bullmq'

const queue = new Queue('documents', { connection: { host: process.env.REDIS_HOST ?? 'localhost', port: 6379 } })
const job = await queue.add('convert', { bucket: 'uploads', key: 'inbox/report.pdf' }, {
  attempts: 2, backoff: { type: 'exponential', delay: 10_000 }, removeOnComplete: 1000,
})
console.log('queued', job.id)
await queue.close()
```

Called twice on a two-slide deck, `convertDocument()` returns `{ prefix: 'pages/bb2976be…', pages: 2, cached: false, version: '2.1.0', reviewPages: [] }` with progress 50 and 100, then `{ prefix: 'pages/bb2976be…', pages: 2, cached: true }`. The processor was run against an S3 emulator with a stand-in `job` object. `worker.mjs` and the enqueue snippet were only syntax-checked, because no Redis server was available.

## Pitfalls {#pitfalls}

- **Count the threads per machine.** `jobs` adds threads for PDF pages to each conversion. Three RQ workers with `jobs=os.cpu_count()` on one machine ask for three times its cores; give each worker a share instead. In Node.js, `concurrency` × `jobs` is the same product.
- **A running conversion is not interrupted cleanly.** RQ's `job_timeout` raises an exception through a signal, which Python only handles once the native call returns. If the job runs 60 seconds past its timeout, the RQ worker kills the job's process. Either way the work is lost, so bound each job with `max_input_bytes` and `max_pages` and set the timeout well above what those allow.
- **Keep the BullMQ event loop free.** BullMQ renews a job's lock from the event loop every `lockDuration / 2`. `convert()` runs on a libuv thread, so renewal carries on during a conversion. Synchronous work in the processor (`readFileSync`, `transform()` on a huge page) can hold renewal up until the lock expires, and the job is then run a second time.
- **Upload `conversion.json` last.** A worker that dies halfway leaves some pages but no report, so the next attempt sees no cache entry and converts again rather than serving half a document.
- **`conversion.json` is snake_case in both languages.** The Node.js report object says `pageCount`, but the file on disk says `page_count`, which is why the cache check reads `cached.page_count`.
- **Serve stored pages as images.** Give them `Content-Type: image/svg+xml`, as the uploads above do, and add the headers in [Safety when the files come from others](web.md#safety) at your CDN or proxy.
