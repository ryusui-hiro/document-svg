# バックグラウンドのジョブキュー

数百ページの PDF は、Web のリクエストで処理するには時間がかかりすぎます。このレシピでは変換をキューに載せます。Web アプリはアップロードを保存してジョブをキューに入れ、ワーカーが複数のスレッドで変換し、すべてのページとそのレポートを S3 に保存します。同じバージョンの document-svg ですでに変換したファイルは飛ばします。Python の [RQ](https://python-rq.org/) 向けに書いてあり、後半では同じジョブを Node.js の [BullMQ](https://docs.bullmq.io/) で示します。

## 全体の流れ {#flow}

1. Web アプリがアップロードを `uploads` バケットに保存し、`convert_document("uploads", key)` をキューに入れます。
2. ワーカーがファイルをダウンロードし、その SHA-256 を計算します。
3. `pages/<sha256>/conversion.json` があり、その `version` がワーカーの変換器のバージョンと同じなら、ジョブはそこで終わります。ページはすでにあるからです。
4. そうでなければ、ワーカーは `jobs` をコア数にして `convert()` を実行し、`page-NNNN.svg` をアップロードして、最後に `conversion.json` をアップロードします。
5. Web アプリは `conversion.json` を読んでページの一覧を作り、各ページを画像として返します。

## インストール {#install}

```bash
python -m pip install document-svg rq boto3
```

RQ には Redis サーバーが必要です。ページの保存先には、S3 互換のストレージならどれでも使えます。

## ジョブ {#code}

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

Web アプリからキューに入れます。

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

そして、変換を行う各マシンでワーカーを起動します。

```bash
rq worker documents --url redis://localhost:6379
```

## 返ってくるもの {#output}

同じ 60 ページの PDF を 2 回キューに入れると、完了したジョブが 2 つできます。1 つ目は変換し、2 つ目はページがすでに保存されていることを見つけます。

```python
{'prefix': 'pages/1bdde578…', 'pages': 60, 'cached': False, 'version': '2.1.0', 'review_pages': []}
{'prefix': 'pages/1bdde578…', 'pages': 60, 'cached': True}
```

バケットには `pages/1bdde578…/page-0001.svg` から `page-0060.svg` までと `conversion.json` が入ります。これは RQ 3.0 で、メモリ上の Redis（`fakeredis`）と S3 エミュレーターに対して実行したもので、デプロイした Redis と S3 に対してではありません。

## バージョンでキャッシュする {#cache}

- **キーは名前ではなく中身です。** 同じファイルを 2 回アップロードすると、名前が何であれ同じ `pages/<sha256>/` フォルダに対応し、変換は 1 回で済みます。
- **どのバージョンがページを描いたかはレポートでわかります。** `conversion.json` には `version` が残っているので、新しい document-svg を持つワーカーは、保存されているページが古いバージョンで作られたことに気づき、ファイルを変換し直します。[レポートを残す](reports.md#keeping)で説明しているとおり、新しいバージョンはページをよりよく描いたり、新しい点について警告したりすることがあります。
- **ワーカーのバージョンもレポートから取ります。** パッケージには `__version__` 属性がないので、`converter_version()` はプロセスごとに一度、1 行の Mermaid のダイアグラムを変換し、そのレポートから `version` を読みます。かかるのは数ミリ秒です。
- **オプションもキーに含めてください。** `precision`、`raster_tones` など、描画が変わるオプションを変更する場合は、それをプレフィックスに加えます。たとえば `pages/<sha256>-p3/` です。

## BullMQ で同じジョブを動かす {#bullmq}

Node.js では、プロセッサーが同じ手順を実行します。Redis なしでテストできるように、プロセッサーは独立したモジュールにしておきます。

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

2 枚のスライドのデッキに対して 2 回呼び出すと、`convertDocument()` は進捗 50 と 100 を伴って `{ prefix: 'pages/bb2976be…', pages: 2, cached: false, version: '2.1.0', reviewPages: [] }` を返し、続いて `{ prefix: 'pages/bb2976be…', pages: 2, cached: true }` を返します。プロセッサーは、S3 エミュレーターと代わりの `job` オブジェクトを使って実行しました。`worker.mjs` とキューに入れるコード片は、Redis サーバーを使えなかったため、構文のチェックだけをしています。

## 落とし穴 {#pitfalls}

- **マシンごとのスレッド数を数えてください。** `jobs` は、それぞれの変換に PDF のページ用のスレッドを加えます。1 台のマシンで `jobs=os.cpu_count()` の RQ ワーカーを 3 つ動かすと、コア数の 3 倍のスレッドを求めることになります。代わりに、各ワーカーにコアを分けて割り当ててください。Node.js では、`concurrency` × `jobs` が同じ掛け算になります。
- **実行中の変換はきれいには中断されません。** RQ の `job_timeout` はシグナルを通して例外を発生させますが、Python がそれを処理するのはネイティブの呼び出しが戻ってからです。ジョブがタイムアウトを 60 秒過ぎても動いていると、RQ のワーカーはジョブのプロセスを強制終了します。どちらの場合も処理は失われるので、各ジョブを `max_input_bytes` と `max_pages` で抑え、タイムアウトはそれらが許す時間より十分に長くしてください。
- **BullMQ のイベントループを空けておいてください。** BullMQ は、`lockDuration / 2` ごとにイベントループからジョブのロックを更新します。`convert()` は libuv のスレッドで動くので、変換中も更新は続きます。プロセッサーの中の同期処理（`readFileSync`、巨大なページに対する `transform()`）は、ロックが期限切れになるまで更新を止めてしまうことがあり、そうなるとジョブがもう一度実行されます。
- **`conversion.json` は最後にアップロードしてください。** 途中で止まったワーカーは、ページの一部だけを残してレポートは残しません。そのため次の試行ではキャッシュが見つからず、文書の半分を返す代わりに変換し直します。
- **`conversion.json` はどちらの言語でも snake_case です。** Node.js のレポートオブジェクトでは `pageCount` ですが、ディスク上のファイルでは `page_count` です。キャッシュのチェックで `cached.page_count` を読んでいるのはそのためです。
- **保存したページは画像として返してください。** 上のアップロードと同じように `Content-Type: image/svg+xml` を付け、CDN やプロキシで[他人から届いたファイルを扱うときの安全対策](web.md#safety)のヘッダーを加えてください。
