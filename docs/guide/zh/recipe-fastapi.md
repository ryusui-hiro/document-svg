# FastAPI 上传端点

本示例是一个 FastAPI 服务：它接收上传的 PDF、Word、Excel、PowerPoint、draw.io 或 BPMN 文件，并以 SVG 返回每一页及其尺寸和警告。它带着大小上限分块读取上传内容，在固定大小的线程池中转换以使事件循环保持空闲，并把每种失败转换为各自的 HTTP 状态。

## 安装 {#install}

```bash
python -m pip install document-svg fastapi uvicorn python-multipart
```

FastAPI 靠 `python-multipart` 读取表单上传。需要 Python 3.10 或更高版本。

## 服务 {#code}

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

各部分的作用：

- 上传内容在一个新建的临时文件夹中保存为 `upload.pdf`（或 `.docx` 等）。客户端发送的文件名从不用作路径，即使转换失败，该文件夹也会被删除。
- 传给 `preview()` 的字节上限与上传上限相同，另加页数上限和返回 SVG 的大小上限，这样普通请求会保持较小。但这不是读取文件时的内存上限，请同时为进程或容器设置内存上限。
- `run_in_executor(pool, …)` 把转换交给四个线程之一，让事件循环去处理其他请求。
- `http_error()` 查看异常类型和消息的开头，这两者是稳定的；它不依赖消息的其余部分，因为那部分可能在版本之间变化。

## 运行 {#run}

```bash
uvicorn app:app --port 8000
curl -F file=@slides.pptx http://localhost:8000/preview
```

## 返回结果 {#output}

对于一个两张幻灯片的 PowerPoint 文件（此处 SVG 文本已截短）：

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

对于无法使用的文件：

| 上传内容 | 状态 | `detail` |
|---|---|---|
| `notes.txt` | 415 | `expected one of ['.bpmn', '.docx', '.drawio', '.pdf', '.pptx', '.xlsx']` |
| 一个改名为 `broken.pdf` 的文本文件 | 422 | `PDF error: couldn't parse input: invalid file header` |
| 一个改名为 `empty.docx` 的 ZIP | 422 | `invalid input: DOCX is missing word/document.xml` |
| 一个 25 MB 的文件 | 413 | `upload is larger than 20971520 bytes` |
| 一个 60 页的 PDF | 413 | `safety limit exceeded: PDF contains 60 pages; maximum is 50` |

## 显示页面 {#show}

在浏览器中，把每个 `svg` 转换为 Blob URL 并交给 `<img>`，同时根据页面尺寸设置 `width` 和 `height`，使布局不会跳动。代码见[在网页中显示页面](web.md#server)指南。不要把 SVG 文本放进 `innerHTML`。

## 常见陷阱 {#pitfalls}

- **FastAPI 会在你的函数运行之前读完整个表单。** Starlette 先把上传内容存入一个 spooled 临时文件，因此上面的循环能阻止你向磁盘写入超过 20 MB 的内容，但客户端此时已经把数据发送完了。请同时在应用前端限制请求体大小，例如在 nginx 中设置 `client_max_body_size 20m;`。
- **不要在 `async def` 端点中直接调用 `preview()`。** 那样会让其他所有请求停下来，直到它完成。把端点写成普通的 `def` 也可行，但这时 FastAPI 会在它共享的 40 个线程的线程池中运行它，即允许同时进行 40 个转换。用你自己的线程池才能决定这个数字。
- **按你的机器确定线程池大小。** 一次转换大约使用一个核心，`jobs` 会为 PDF 页面再增加线程。四个工作线程加 `jobs=1` 适合四核机器。
- **转换无法取消。** 如果客户端断开连接，线程仍会完成它的工作。限制一个请求所需时间的，是输入上限和页数上限。
- **大文档会产生大响应。** 五十个内容复杂的页面可能有数十 MB 的 JSON。对于长文档，请在后台转换，并逐页提供页面，如[任务队列示例](recipe-queue.md)所示。
- **保留客户端发送的扩展名。** 对于 PDF 和 Office 文件，扩展名决定文件的读取方式，因此保存的副本保留它。扩展名错误的文件（例如以 `report.docx` 上传的 PDF）不会被当作 PDF 读取：它会以 422 失败（`ZIP error: invalid Zip archive: Could not find EOCD`），而这正是应该给出的答复。
