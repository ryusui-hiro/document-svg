# 无服务器函数

一个 AWS Lambda 函数：它转换上传到某个 S3 存储桶的每个文档，并把文档的页面连同报告写入第二个存储桶。同样的代码可以在任何提供 Linux 上的 Python 运行时和可写 `/tmp` 的函数平台上运行。本页末尾介绍 Cloud Run，它运行的是 [Docker 示例](recipe-docker.md)中的容器。

## 函数 {#code}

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

## 打包 {#package}

Lambda 运行在 Linux 上，因此无论你在哪种机器上构建，都要把 Linux wheel 安装进包中。请选择与函数相同的架构：

```bash
python -m pip install --platform manylinux_2_28_x86_64 --only-binary=:all: \
  --python-version 3.12 --implementation cp --target package document-svg
cp handler.py package/
cd package && zip -qr ../function.zip . && cd ..
```

对于 Arm（Graviton）函数，请使用 `manylinux_2_28_aarch64`。zip 文件大约 13 MB，解压后大约 30 MB，远在 Lambda 的上限之内。`boto3` 是 Lambda Python 运行时的一部分，不需要打包。

按以下方式配置函数：

| 设置 | 值 |
|---|---|
| 运行时 | `python3.12` 或更高版本 |
| 处理程序 | `handler.handler` |
| 环境变量 | `PAGES_BUCKET` = 存放页面的存储桶 |
| 内存 | 对于数百页的文档，2048 MB 或更多；CPU 随内存增加 |
| 超时 | 足以处理你最大的文档，例如 5 分钟 |
| 临时存储（`/tmp`） | 至少为最大输入及其页面合计的两倍；默认值为 512 MB |
| 触发器 | 上传存储桶上的 S3 "All object create events" |

## 返回结果 {#output}

一个包含三个上传的测试事件（一个文件名带空格的 Word 文件、一个损坏的 PDF 和一个文本文件）返回：

```json
[
  {"key": "inbox/Q3 report.docx", "pages": 2, "version": "2.1.0"},
  {"key": "inbox/broken.pdf", "error": "PDF error: couldn't parse input: invalid file header"},
  {"key": "inbox/notes.txt", "skipped": "unsupported type"}
]
```

页面存储桶中包含：

```text
inbox/Q3 report.docx.pages/conversion.json
inbox/Q3 report.docx.pages/page-0001.svg
inbox/Q3 report.docx.pages/page-0002.svg
```

以上是在本地运行的：用该事件调用 `handler()`，并连接一个 S3 模拟器；为编写本指南，它并未部署到 AWS。

## 冷启动 {#cold-start}

- 在文件顶部 `import document_svg`，而不是在 `handler()` 内部导入。这样模块只在冷启动时加载一次，之后每次热调用都会复用它。在本地，导入大约需要 12 ms；在 Lambda 上，首次加载还要从包中读取模块。
- 转换器在两次调用之间不保留任何状态，因此热容器转换下一个文件的方式与全新容器完全相同。
- 如果冷启动对交互功能有影响，请用预置并发让函数保持热状态，或使用 [Docker 示例](recipe-docker.md)中始终运行的服务。

## 常见陷阱 {#pitfalls}

- **使用 Python 3.12 或更高版本的运行时。** 这些运行时运行在 Amazon Linux 2023 上。`python3.11` 及更早的运行时运行在 Amazon Linux 2 上，其 glibc 2.26 对 `manylinux_2_28` wheel 来说太旧，导入会失败。
- **把页面写入另一个存储桶。** 如果写回触发该函数的存储桶，每个页面都会再次启动函数。（处理程序会跳过 `.svg` 文件，但每次启动你都要付费。）
- **`/tmp` 在热调用之间保留。** 没有删除的内容会留下来并占满空间。`TemporaryDirectory` 在处理完每个文件后都会清理，包括失败的文件。
- **S3 键以 URL 编码形式到达。** `Q3 report.docx` 会以 `Q3+report.docx` 到达；`unquote_plus()` 会把它还原。
- **不要因为坏文件而抛出异常。** S3 以异步方式调用函数，Lambda 会把失败的调用重试两次。损坏的文件每次都会以同样方式失败，因此处理程序记录错误后继续处理。真正的基础设施错误（S3 不可用）则应让它抛出，以便重试。
- **不要从 API Gateway 函数返回页面。** 同步 Lambda 响应的上限为 6 MB，几个内容复杂的页面就会超过。请像这里一样存储页面，并返回它们的位置。

## Cloud Run {#cloud-run}

Cloud Run 可以原样运行 [Docker 示例](recipe-docker.md)中的容器：

```bash
gcloud run deploy docsvg-preview --source . --memory 2Gi --cpu 2 --concurrency 4 --timeout 300
```

- `--concurrency 4` 与 FastAPI 应用中四个线程的线程池相匹配，因此 Cloud Run 会启动另一个实例，而不是在一个实例内排队等待第五个转换。
- 容器的文件系统保存在内存中，因此临时上传内容会计入 `--memory`。`preview()` 不写入其他任何内容，这就是 Web 示例使用它而不是 `convert()` 的原因。
- 在默认的基于请求的计费方式下，实例只有在处理请求时才保证获得 CPU。请像这些示例一样在请求内完成转换；对于应在响应之后继续进行的工作，请使用[任务队列示例](recipe-queue.md)。
