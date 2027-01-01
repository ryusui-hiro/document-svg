# Python

`document-svg` 包在你的 Python 进程内运行与命令行相同的转换器。

它不需要服务器，并在转换期间释放 GIL，因此其他线程可以继续运行。本指南先介绍四个函数，然后给出批量任务、notebook、Web 服务和错误处理的完整示例。

## 开始之前 {#before}

- Windows、macOS 或 Linux（x64 或 Arm64）上的 Python 3.10 或更高版本。
- 该包已安装在运行你代码的环境中。[安装](installation.md#python)介绍了虚拟环境和 uv。

```bash
python -m pip install document-svg
```

## 快速示例 {#quick}

```python
from document_svg import preview

result = preview("report.pdf")
print(result["page_count"], "pages")
svg_text = result["pages"][0]["svg"]   # the first page, as SVG text
```

## 四个函数 {#functions}

```python
from document_svg import convert, preview, reverse, transform
```

| 函数 | 作用 | 返回值 |
|---|---|---|
| `preview(path, **options)` | 转换一个文件，并以 SVG 文本返回所有页面。不向磁盘写入任何内容。 | `PreviewReport`（一个 dict） |
| `convert(path, folder, **options)` | 转换一个文件，并把 `page-NNNN.svg` 和 `conversion.json` 写入一个新的或空的文件夹。 | `ConversionReport`（一个 dict） |
| `reverse(svg_or_folder, path, *, max_input_bytes=None, max_pages=None)` | 把 SVG 页面打包为 PPTX、DOCX、XLSX、PDF、draw.io、DXF、PNG 及其他格式；由 `path` 的扩展名决定。 | `ReverseReport`（一个 dict） |
| `transform(svg, **options)` | 压缩、舍入、重新着色 SVG，或使其自适应尺寸。 | 输入为 `str` 时返回 `str`，输入为 `bytes` 时返回 `bytes` |

路径可以是 `str` 或 `pathlib.Path`。所有选项都只能以关键字参数传入。报告是普通字典，字段与 `conversion.json` 相同，并定义为 `TypedDict`，因此编辑器和类型检查器知道它们的键。`document_svg.__version__` 是已安装的版本。

## preview()：内存中的页面 {#preview}

```python
from document_svg import preview

result = preview("quarterly-report.xlsx", max_pages=50)

print(result["source_format"], result["page_count"], "pages")
for page in result["pages"]:
    size = f'{page["width_points"]:.0f}×{page["height_points"]:.0f} pt'
    print(page["number"], size, page["warnings"])

svg_text = result["pages"][0]["svg"]   # complete SVG markup, a str
```

`preview()` 适合用于应用：返回页面的 API、显示页面的桌面工具、检查页面的测试。另有两个选项限制返回的 SVG 可占用的内存：`max_svg_bytes` 针对单个页面（默认 64 MiB），`max_total_svg_bytes` 针对所有页面（默认 256 MiB）。

> [!TIP]
> 当文档或任一页面有警告时，`result["needs_review"]` 为 `True`。用它把结果标记为需要人工检查，而不是将其作为精确结果显示。

## convert()：磁盘上的页面 {#convert}

```python
from pathlib import Path
from document_svg import convert

out = Path("preview/report")
report = convert("report.pdf", out, jobs=4)

for page in report["pages"]:
    print(out / page["svg"])          # preview/report/page-0001.svg …
```

- 文件夹必须是新的或空的。已有文件从不会被覆盖；文件夹非空时，会在写入任何内容之前抛出 `ValueError`。
- `jobs=4` 同时转换四个 PDF 页面。其他格式逐页转换，因此 `jobs` 对它们没有影响。
- `svgz=True` 改为写出 `page-NNNN.svgz`：内容是同样的 SVG，经 gzip 压缩。

## 选项 {#options}

`preview()` 和 `convert()` 接受相同的选项。默认值对于并非你自己制作的文件也是安全的。

| 选项 | 默认值 | 作用 |
|---|---|---|
| `jobs` | `1` | 同时转换的 PDF 页数。 |
| `max_pages` | `10000` | 最多写出的页面、幻灯片或工作表数。 |
| `max_input_bytes` | 512 MiB | 最大输入文件大小。处理上传文件时请调低。 |
| `max_zip_entry_bytes` | 128 MiB | PDF 或基于 ZIP 的文件中单个部件解压后的最大大小。 |
| `max_xml_events` | `5000000` | 每个部件最多的 XML 解析步数。 |
| `precision` | `5` | 坐标的小数位数。`2` 可得到更小的文件。 |
| `include_metadata` | `True` | `False` 会在每个 SVG 中省略来源元数据。 |
| `outline_embedded_pdf_text` | `False` | 把 PDF 和 Word 文件的嵌入字体绘制为轮廓。 |
| `embed_drawio_source` | `False` | 在每个 SVG 中保留 draw.io 源数据，以便再次编辑。 |
| `raster_tones` | `8` | 描摹图像时的灰度级数，1–16。 |
| `raster_fidelity` | `"standard"` | `"high"` 更贴近地描摹图像，文件更大。 |
| `stencil_paths` | `None` | draw.io 形状库，以路径列表形式给出。 |
| `svgz` | `False` | 仅限 `convert()`：写出 gzip 压缩的页面。 |

## 示例：并行转换一个文件夹 {#batch}

由于转换会释放 GIL，线程池可以在多个核心上同时转换多个文件：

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

## 示例：在 Jupyter 中显示页面 {#jupyter}

```python
from IPython.display import SVG, display
from document_svg import preview

result = preview("slides.pptx", max_pages=5)
for page in result["pages"]:
    display(SVG(page["svg"]))
```

页面以内联方式显示，缩放时保持清晰。docsvg 从不在其 SVG 中写入脚本或外部引用，因此 notebook 只会绘制它们。

## 示例：用 FastAPI 实现上传预览 API {#fastapi}

`preview()` 从路径读取，因此先把上传的内容保存到临时文件。对于来自陌生人的文件，请调低上限，并在工作线程中运行转换，使事件循环保持空闲：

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

在页面上，请按[在网页中显示页面](web.md)中的方法，通过带 Blob URL 的 `<img>` 显示每个 `svg`。不要把 SVG 文本插入你的 HTML。

## 示例：为网站整理 SVG {#transform}

```python
from pathlib import Path
from document_svg import transform

raw = Path("preview/report/page-0001.svg").read_text(encoding="utf-8")
small = transform(raw, minify=True, precision=2, remove_metadata=True)
Path("site/report.svg").write_text(small, encoding="utf-8")

icon = transform(Path("logo.svg").read_bytes(), monochrome="#111827", responsive=True)  # bytes in, bytes out
```

| 选项 | 作用 |
|---|---|
| `minify=True` | 删除注释和多余空白。 |
| `precision=2` | 把坐标舍入到 2 位小数（0–12）。 |
| `remove_metadata=True` | 删除 `<metadata>`、`<desc>` 和 `data-*` 属性。 |
| `monochrome="#111827"` | 用同一种颜色绘制所有填充和描边。 |
| `responsive=True` | 去掉固定的宽度和高度，使 SVG 填满其容器。 |
| `clean_paths=True` | 删除长度为零的路径段和重复的闭合。 |
| `strip_empty_groups=True` | 删除不绘制任何内容的组。 |
| `style_classes=True` | 把重复出现的 fill、stroke 和字体属性各合并为一条 `<style>` 规则。渲染结果相同，但只读取属性而不读取 CSS 的工具会丢失这些样式。 |

## 示例：把 SVG 页面写回 PowerPoint {#reverse}

```python
from document_svg import convert, reverse

convert("contract.pdf", "work/contract")
report = reverse("work/contract", "contract-review.pptx")
print(report["output_format"], report["page_count"], report["warnings"])
```

每个 SVG 页面变成一张幻灯片，其中是该页面的矢量图片，审阅者可以在上面添加批注。原文档的结构（段落、表格、公式）不会重建，报告会在警告中说明这一点。

如果想要可编辑的形状和文本框，请传入 `editable=True`（仅限 PPTX、DOCX、XLSX 和 draw.io）。报告中会多出 `editable` 项：

```python
report = reverse("work/contract", "contract-editable.pptx", editable=True)
summary = report["editable"]
print(summary["shapes"], summary["text_boxes"], summary["element_pictures"])
print(summary["picture_reasons"])  # what stayed a picture, and why
```

位置和字体是近似的，原来的样式和版式仍然不会恢复。参见[可编辑的形状和文字](cli.md#reverse-editable)。

## 错误 {#errors}

| 异常 | 何时抛出 | 消息示例 |
|---|---|---|
| `ValueError` | 输入无效或不受支持、输出文件夹非空，或达到了安全上限。 | `safety limit exceeded: input is 54310 bytes; maximum is 10 bytes` |
| `OSError` | 无法读取或写入某个文件。 | `I/O error: No such file or directory (os error 2)` |
| `RuntimeError` | 其他任何情况，例如 PDF、ZIP 或 XML 结构损坏。 | |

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

## 线程、进程与内存 {#performance}

- 一次转换使用一个核心，另加用于 PDF 页面的 `jobs` 个工作线程。线程池中的多个转换会并行运行。
- 大文件逐页转换，因此内存占用取决于最大的页面，而不是整个文件。报告中的 `largest_page_ir_bytes` 显示该页面的大小。
- 对于长时间运行的服务，请把 `max_input_bytes`、`max_pages` 和 `max_total_svg_bytes` 设置得足够低以适合你的机器，并在固定大小的池中运行转换。

## 注意事项 {#pitfalls}

> [!WARNING]
> **输出文件夹必须是新的或空的。** 对于已有文件的文件夹，`convert()` 会在写入任何内容之前抛出 `ValueError`。

> [!WARNING]
> **包名和模块名不同。** 安装的是 `document-svg`，导入的是 `document_svg`。`No module named 'document_svg'` 表示该包安装在另一个环境中。

> [!WARNING]
> **绝不要把 SVG 文本插入 HTML。** 通过 `<img>` 显示每一页；对于来自 `preview()` 的文本，请使用 Blob URL。参见[在网页中显示页面](web.md#safety)。

> [!WARNING]
> **为上传文件调低上限。** 默认值适用于你信任的文件。对于来自陌生人的文件，请像 [FastAPI 示例](#fastapi)那样设置 `max_input_bytes`、`max_pages` 和 `max_total_svg_bytes`。

> [!WARNING]
> **`jobs` 只能加速 PDF。** 其他格式逐页转换，因此 `jobs` 对它们没有影响。

## 相关页面 {#related}

- [参考：Python](https://ryusui-hiro.github.io/document-svg/reference.html#python): 所有函数、选项和返回类型。
- [阅读转换报告](reports.md): `convert()` 和 `preview()` 返回的字典中的字段。
- [在网页中显示页面](web.md): 安全地把页面显示到屏幕上。
- [Node.js](node.md): JavaScript 和 TypeScript 中的同一套 API。
