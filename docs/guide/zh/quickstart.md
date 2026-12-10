# 快速入门

用大约五分钟转换一个文件、查看输出结果，并在网页中显示这些页面。

任何 PDF、Word、Excel 或 PowerPoint 文件都可以；示例使用一个名为 `slides.pptx` 的幻灯片文件。

## 开始之前 {#before}

- 已[安装](installation.md)其中一个包：命令、Python、Node.js 或 Rust。
- 一个用来试验的文档，例如 `slides.pptx`。

## 转换文件 {#convert}

选择你安装的那一种。每个示例做的事情相同：转换 `slides.pptx`，并把页面写入文件夹 `out/slides`。

<!-- tabs -->
### 命令行

```bash
docsvg slides.pptx --output out/slides
```

```text
converted PPTX 2 page(s) to out/slides in 5 ms
```

### Python

```python
from document_svg import convert

report = convert("slides.pptx", "out/slides")
print(report["page_count"], "pages")
```

### Node.js

```javascript
const { convert } = require('document-svg')

convert('slides.pptx', 'out/slides').then((report) => {
  console.log(report.pageCount, 'pages')
})
```

### Rust

```rust
use document_svg::{convert_path, ConvertOptions};

fn main() -> document_svg::Result<()> {
    let report = convert_path("slides.pptx", "out/slides", &ConvertOptions::default())?;
    println!("{} pages", report.page_count);
    Ok(())
}
```
<!-- /tabs -->

## 查看结果 {#result}

输出文件夹中现在每页有一个 SVG，另有一份报告：

```text
out/slides/
├── page-0001.svg
├── page-0002.svg
└── conversion.json
```

在任意浏览器中打开一个 `page-NNNN.svg` 文件：它看起来与幻灯片一致。每个文件都是普通的 SVG 图像：可以放进 `<img>` 标签、README、wiki 页面或聊天消息中，任意缩放都保持清晰。

`conversion.json` 描述整个转换任务：

```json
{
  "converter": "document-svg",
  "version": "2.1.0",
  "source_format": "pptx",
  "page_count": 2,
  "pages": [
    {
      "number": 1,
      "svg": "page-0001.svg",
      "width_points": 720.0,
      "height_points": 405.0,
      "warning_count": 0,
      "warnings": []
    }
  ],
  "warnings": []
}
```

最重要的字段：

| 字段 | 含义 |
|---|---|
| `page_count` | 写出了多少页。 |
| `pages[].width_points`、`height_points` | 页面尺寸，单位为点（1/72 英寸）。720 × 405 是 16:9 的幻灯片。 |
| `pages[].warnings` | 该页上无法精确绘制的内容，例如被简化的效果或缺失的字体。 |
| `warnings` | 针对整个文档的同类信息。 |

`warnings` 列表为空，表示 document-svg 不知道有任何需要近似处理的内容。这并不保证与原件逐像素一致：参见[概念](concepts.md#warnings)。

## 不写文件直接转换 {#preview}

在应用中，你通常需要的是 SVG 文本，而不是文件。`preview()` 在内存中返回所有页面，不在磁盘上留下任何内容：

<!-- tabs -->
### Python

```python
from document_svg import preview

result = preview("slides.pptx")
first_page = result["pages"][0]["svg"]   # the complete SVG as a string
if result["needs_review"]:
    print("Some content was approximated:", result["warnings"])
```

### Node.js

```javascript
const { preview } = require('document-svg')

const result = await preview('slides.pptx')
const firstPage = result.pages[0].svg
if (result.needsReview) console.warn('Some content was approximated', result.warnings)
```
<!-- /tabs -->

当文档或任一页面有警告时，`needs_review`（Node.js 中为 `needsReview`）为 true，因此应用可以标记该页面，交给人工检查。

## 在网页中显示页面 {#show}

SVG 页面就是一张图像。最安全的显示方式是 `<img>` 元素，它会显示图形，但从不运行其中的任何内容：

```html
<img src="out/slides/page-0001.svg" alt="Slide 1" width="720" height="405">
```

如果你拿到的是 SVG 文本（来自 `preview()`），请先把它转换为 Blob URL。npm 包为此提供了一个辅助函数，它还会检查该 SVG：

```javascript
import { createSvgPreviewUrl, revokeSvgPreviewUrl } from 'document-svg/preview-ui'

const url = createSvgPreviewUrl(svgText)
img.src = url
// later, when the image is removed:
revokeSvgPreviewUrl(url)
```

[在网页中显示页面](web.md)介绍了服务器、Electron 以及在浏览器内转换。

## 注意事项 {#pitfalls}

> [!WARNING]
> **输出文件夹必须是新的或空的。** 转换到已有文件的文件夹时，会在写入任何内容之前失败。

> [!WARNING]
> **没有警告并不意味着逐像素一致。** `warnings` 列表为空，表示 document-svg 不知道有任何需要近似处理的内容。参见[概念](concepts.md#warnings)。

> [!WARNING]
> **通过 `<img>` 显示 SVG 文本。** 绝不要把它插入你的 HTML。请把它转换为 Blob URL，如[在网页中显示页面](#show)所示。

## 相关页面 {#related}

- [命令行](cli.md): 转换整个文件夹的文件，使用各个选项，整理和压缩 SVG。
- [Python](python.md): 批量任务、notebook、Web 服务和错误处理。
- [Node.js](node.md): 在 Express 和 Electron 中预览上传的文件，支持 TypeScript。
- [概念](concepts.md): 转换会保留什么、近似处理什么，以及原因。
