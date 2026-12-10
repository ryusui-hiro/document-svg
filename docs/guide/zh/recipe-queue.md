# 后台任务队列

几百页的 PDF 需要的时间对 Web 请求来说太长了。本示例把转换放进队列：Web 应用存储上传内容并把任务加入队列，工作进程用多个线程转换它，把每个页面及其报告存入 S3，并跳过已用同一版本 document-svg 转换过的文件。示例针对 Python 中的 [RQ](https://python-rq.org/) 编写，后文还给出了 Node.js 中 [BullMQ](https://docs.bullmq.io/) 的同一任务。

## 整体流程 {#flow}

1. Web 应用把上传内容存入 `uploads` 存储桶，并把 `convert_document("uploads", key)` 加入队列。
2. 工作进程下载该文件并计算其 SHA-256。
3. 如果 `pages/<sha256>/conversion.json` 已存在，且其中的 `version` 与工作进程的转换器版本相同，任务就此结束：页面已经存在。
4. 否则，工作进程以与其核心数相同的 `jobs` 运行 `convert()`，上传 `page-NNNN.svg`，最后再上传 `conversion.json`。
5. Web 应用读取 `conversion.json` 以列出页面，并把每个页面作为图像提供。

## 安装 {#install}

```bash
python -m pip install document-svg rq boto3
```

RQ 需要一个 Redis 服务器。页面可以存放在任何兼容 S3 的存储中。

## 任务 {#code}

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

在 Web 应用中把它加入队列：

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

然后在每台转换机器上启动一个工作进程：

```bash
rq worker documents --url redis://localhost:6379
```

## 返回结果 {#output}

把同一个 60 页的 PDF 加入队列两次，会得到两个已完成的任务。第一个转换它，第二个发现页面已经存储：

```python
{'prefix': 'pages/1bdde578…', 'pages': 60, 'cached': False, 'version': '2.1.0', 'review_pages': []}
{'prefix': 'pages/1bdde578…', 'pages': 60, 'cached': True}
```

存储桶中包含 `pages/1bdde578…/page-0001.svg` 到 `page-0060.svg`，以及 `conversion.json`。以上是用 RQ 3.0 针对内存中的 Redis（`fakeredis`）和一个 S3 模拟器运行的，而不是针对已部署的 Redis 和 S3。

## 按版本缓存 {#cache}

- **键是内容，而不是文件名。** 同一个文件上传两次，无论用什么名字，都对应同一个 `pages/<sha256>/` 文件夹，只转换一次。
- **报告说明了是哪个版本绘制的页面。** `conversion.json` 保存了 `version`，因此装有更新版 document-svg 的工作进程能看出已存储的页面来自旧版本，并重新转换该文件。新版本可能把页面绘制得更好，或对新的问题发出警告，如[保存报告](reports.md#keeping)所述。
- **工作进程的版本同样来自报告。** 该包没有 `__version__` 属性，因此 `converter_version()` 在每个进程中转换一次只有一行的 Mermaid 图表，并从该报告中读取 `version`。这需要几毫秒。
- **选项也应放进键中。** 如果你更改了 `precision`、`raster_tones` 或其他会改变绘制结果的选项，请把它加入前缀，例如 `pages/<sha256>-p3/`。

## 用 BullMQ 实现同一任务 {#bullmq}

在 Node.js 中，处理器执行同样的步骤。把它放在单独的模块中，这样不需要 Redis 就能测试：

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

对一个两张幻灯片的演示文稿调用两次，`convertDocument()` 先返回 `{ prefix: 'pages/bb2976be…', pages: 2, cached: false, version: '2.1.0', reviewPages: [] }`，进度为 50 和 100，然后返回 `{ prefix: 'pages/bb2976be…', pages: 2, cached: true }`。处理器是针对一个 S3 模拟器、用一个模拟的 `job` 对象运行的。`worker.mjs` 和加入队列的代码片段只做了语法检查，因为没有可用的 Redis 服务器。

## 常见陷阱 {#pitfalls}

- **按机器计算线程数。** `jobs` 会为每个转换增加处理 PDF 页面的线程。一台机器上三个使用 `jobs=os.cpu_count()` 的 RQ 工作进程，会要求三倍于核心数的线程；请改为给每个工作进程分配一部分。在 Node.js 中，`concurrency` × `jobs` 是同样的乘积。
- **正在运行的转换无法被干净地中断。** RQ 的 `job_timeout` 通过信号抛出异常，而 Python 要等原生调用返回后才会处理它。如果任务超出超时 60 秒仍在运行，RQ 工作进程会杀死该任务的进程。无论哪种情况，工作成果都会丢失，因此请用 `max_input_bytes` 和 `max_pages` 限制每个任务，并把超时设得远高于这些上限所允许的时间。
- **让 BullMQ 的事件循环保持空闲。** BullMQ 每隔 `lockDuration / 2` 就在事件循环中续期任务的锁。`convert()` 在 libuv 线程上运行，因此转换期间续期会继续进行。处理器中的同步工作（`readFileSync`、对巨大页面调用 `transform()`）可能会把续期拖延到锁过期，任务随后会被再运行一次。
- **最后上传 `conversion.json`。** 中途终止的工作进程会留下部分页面但没有报告，因此下一次尝试看不到缓存条目，会重新转换，而不是提供半个文档。
- **在两种语言中，`conversion.json` 都使用 snake_case。** Node.js 的报告对象写作 `pageCount`，但磁盘上的文件写作 `page_count`，这就是缓存检查读取 `cached.page_count` 的原因。
- **以图像形式提供已存储的页面。** 像上面的上传那样为它们设置 `Content-Type: image/svg+xml`，并在你的 CDN 或代理上添加[文件来自他人时的安全](web.md#safety)中的响应头。
