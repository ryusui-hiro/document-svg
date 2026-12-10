# Flask 上传端点

这是用 Flask 实现的 [FastAPI 示例](recipe-fastapi.md)，适用于已经在 WSGI 服务器上运行的应用。Flask 在各自的线程中处理每个请求，而 document-svg 在转换期间释放 GIL，因此端点可以直接调用 `preview()`。

## 安装 {#install}

```bash
python -m pip install document-svg flask
```

## 端点 {#code}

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

`MAX_CONTENT_LENGTH` 使 Flask 在视图读取超过该大小的请求时立即返回 413，此时还没有保存任何内容。同一个数字也用作 `max_input_bytes`。

## 运行 {#run}

```bash
flask --app app run --port 8000
curl -F file=@report.pdf http://localhost:8000/preview
```

对于一个两页的 PDF，响应是 `{"needs_review": false, "pages": [{"number": 1, "svg": "<?xml …", "warnings": []}, {"number": 2, …}]}`。损坏的 PDF 会得到 422 和 `{"error": "PDF error: couldn't parse input: invalid file header"}`，25 MB 的上传会得到 Flask 自带的 413 页面。

## 用于生产环境 {#production}

用固定数量的线程运行它，这个数量就是同时进行的最多转换数：

```bash
python -m pip install gunicorn
gunicorn --workers 2 --threads 4 app:app
```

两个进程各有四个线程，最多可同时转换八个文件。请按你的核心数和内存确定这个数字，如 [FastAPI 示例](recipe-fastapi.md#pitfalls)所述。

## Django {#django}

同样的视图在 Django 中也能使用，只需改用 `request.FILES["file"]`：把它的 `chunks()` 写入临时文件，调用 `preview()`，然后返回一个 `JsonResponse`。Django 会把超过 `FILE_UPLOAD_MAX_MEMORY_SIZE` 的上传内容存入临时文件，但不对文件大小设置上限，因此请自己检查 `upload.size`，并把同一个数字作为 `max_input_bytes` 传入。

## 常见陷阱 {#pitfalls}

- **开发服务器不适用于生产环境。** `flask run` 适合试用端点；生产环境请在代理之后使用 gunicorn、uWSGI 或 Waitress。
- **没有 `MAX_CONTENT_LENGTH` 就没有上限。** 这时 Flask 会接受任意大小的上传，并在你的视图运行之前把它存储下来。
- **Gevent 和 eventlet 工作进程没有帮助。** 转换是原生代码，不是绿色线程可以让出控制权的 I/O。请使用线程。
