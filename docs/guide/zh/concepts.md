# document-svg 的工作原理

本页说明转换过程中发生了什么，以便你预判结果：哪些内容精确保留，哪些被近似处理，哪些从不尝试。

## 开始之前 {#before}

- 阅读本页无需安装任何东西。如果想边读边试，需要 docsvg，以及包含 `samples/source/` 的仓库检出目录。

## 用一个文件看看 {#quick}

```bash
docsvg samples/source/sample.docx --output out/sow
jq '{source_format, page_count, pages: [.pages[] | {number, warnings}]}' out/sow/conversion.json
```

报告会给出检测到的格式、页数，以及每一页被近似处理的内容。下面各节说明这些信息分别从何而来。

## 从文件到页面 {#pipeline}

每次转换都经过同样的四个步骤：

1. **检测。** 根据扩展名选择格式，当扩展名缺失或过于通用时还会查看文件的开头字节。基于 ZIP 的格式（Office、EPUB、3MF）通过其内容识别。
2. **读取。** 该格式的读取器解析文件，并对大小、页数、解压后的部件和 XML 步数施加安全上限。文件中的任何内容都不会被执行或获取。
3. **布局。** 读取器生成页面模型：已定位的路径、文本段、图像和组，单位为点。所有格式都使用同一模型，因此幻灯片、平面图和 BPMN 流程都会输出为同一类 SVG。
4. **写出。** 每个页面一旦就绪，就写出为一个 SVG。因此大文档逐页转换，内存占用以最大的页面为限，而不是整个文件。

报告（`conversion.json`，或 `convert()` 和 `preview()` 返回的对象）最后写出，列出每个页面及其尺寸和警告。

## 结果有多忠实？ {#tiers}

[格式页面](https://ryusui-hiro.github.io/document-svg/formats.html)用四个字母为各格式评级：

| 评级 | 含义 | 示例 |
|---|---|---|
| **A** 绘制 | 按文件本身的内容绘制，不做猜测。没有绘制的部分写在各格式的说明里。 | PDF、PowerPoint、Excel、Word、draw.io、BPMN、DXF、Gerber、CSV，以及大多数格式 |
| **B** 描摹 | 轮廓根据像素描摹，因此形状接近但不精确。 | PNG、JPEG、BMP、GIF、WebP 和 PNM 图像 |
| **C** 重建 | 表格或连接等结构根据图形推断。请检查结果。 | 旧的二进制 Word（`.doc`）和 PowerPoint（`.ppt`）；大多数根据 SVG 重建表格或代码的 `reverse` 输出 |
| **D** 仅概要 | 只列出名称、数量或文件头信息，不显示图形、正文或数值。 | `.idml`、`.accdb`、`.3dm`、`.jt`，以及比 R12 新的 `.dwg` |

`reverse` 也使用同样的字母评级：把 SVG 写入某种格式时，如果几何图形可以原样转移（PDF、DXF、PNG），评级为 **A**；如果 docsvg 必须推断结构，例如为 CSV 文件推断单元格，评级为 **C**。

评级描述的是格式整体。某个具体文件仍可能用到被近似处理的功能；这些会以警告的形式出现。

## 警告 {#warnings}

警告是 document-svg 在告诉你它无法精确绘制某些内容。典型的警告有：

| 警告涉及 | 发生了什么 |
|---|---|
| 字体 | 文档要求使用一种未嵌入的字体。SVG 会写出该字体名称及备用字体；最终字形由查看器的字体决定。 |
| 效果 | 阴影、发光、3-D 或混合模式被简化为最接近的平面形式。 |
| Word 分页 | Word 没有固定的页面；docsvg 自行排版页面，因此换行和分页位置可能与 Word 不同。 |
| 嵌入对象 | 没有可绘制预览的图表、视频或 OLE 对象显示为占位符。 |
| 库形状 | 来自未通过 `--stencils` 传入的形状库的 draw.io 形状，会绘制为带标签的方框。 |

只要存在任何警告，`needs_review`（Node.js 中为 `needsReview`）就为 true。列表为空表示 docsvg 不知道有任何近似处理，而不是保证结果与原应用程序完全一致；字体和渲染引擎仍有差异。

## 文本保持为文本 {#text}

文本以 SVG `<text>` 写出，因此可以被选中、搜索，也可以被屏幕阅读器和语言模型读取。有两个例外：`--outline-embedded-pdf-text` 为了外观精确而把 PDF 和 Word 文件的嵌入字体绘制为形状；描摹得到的图像完全不含文本。

## 用 reverse 写回 {#reverse}

`reverse` 把 SVG 页面打包为另一种格式。它不会重建原应用程序的结构：默认情况下，页面会变成幻灯片或文档中的一张矢量图片，而不是可编辑的段落、单元格或幻灯片版式。例外是 draw.io（用 `--embed-drawio-source` 生成的 SVG 会恢复为可编辑的形状），以及 CAD、CAM 和 3D 格式，它们会以线条和形状的形式接收 SVG 的几何图形。

加上 `--editable` 后，PowerPoint、Word、Excel 和 draw.io 输出会根据页面所画的内容重建为可编辑的形状、文本框、段落、单元格和连接线。这仍然是对所画内容的读取，而不是对原文件的读取，因此样式、版式和公式不会恢复，位置和字体是近似的，无法重建的内容保留为图片并在报告中列出。参见[可编辑的形状和文字](cli.md#reverse-editable)。

## 安全模型 {#safety}

- **仅在本地。** 没有网络访问、没有遥测、不检查更新。
- **惰性输入。** 宏、脚本、外部关系、远程图像和 DTD 从不被执行、获取或展开。
- **有限的工作量。** 每个读取器都在输入大小、解压后大小、页数和 XML 解析步数的上限下运行，达到上限就报错停止。但这不是内存上限，不可信的文件请在限制了内存的进程里转换。
- **不覆盖文件。** 输出文件夹必须是新的或空的。
- **干净的输出。** SVG 不含脚本、事件处理器或外部引用。尽管如此，来自他人的 SVG 仍应通过 `<img>` 显示，如[在网页中显示页面](web.md#safety)中所述。

document-svg 无法保证的内容，以及如何报告漏洞：[安全与上限](https://ryusui-hiro.github.io/document-svg/safety.html)。

## 注意事项 {#pitfalls}

> [!WARNING]
> **警告列表为空并不是保证。** 它表示 docsvg 不知道有任何近似处理。字体和渲染引擎仍与原应用程序有差异。

> [!WARNING]
> **评级描述的是格式，而不是文件。** 评级为 A 的文件仍可能用到被近似处理的功能；这会以警告的形式出现。

> [!WARNING]
> **`reverse` 不会重建结构。** 页面会变成矢量图片，draw.io 以及 CAD、CAM 和 3D 格式除外。参见[用 reverse 写回](#reverse)。

> [!WARNING]
> **干净的输出也应放进 `<img>`。** 来自他人的 SVG 应通过 `<img>` 显示，如[在网页中显示页面](web.md#safety)中所述。

## 相关页面 {#related}

- [阅读转换报告](reports.md): 报告的每个字段，以及如何据此处理。
- [支持的格式](https://ryusui-hiro.github.io/document-svg/formats.html): 每种格式的评级。
- [安全与上限](https://ryusui-hiro.github.io/document-svg/safety.html): document-svg 无法保证的内容。
- [document-svg 内部结构](internals.md): 同样的处理流程在代码中的样子。
