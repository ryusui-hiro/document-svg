# PDF 与 Office 文档

PDF、Word、Excel 和 PowerPoint 文件的每一页、每张幻灯片或工作表打印出的每一页都会变成一个 SVG。

它们是大多数人最先转换的文件。本指南说明每种文件会变成什么、哪些选项值得关注，以及对旧格式能期待什么，以便你告诉用户他们将看到什么。

![示例季度回顾演示文稿的第 2 张幻灯片，已转换为 SVG](https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0002.svg)

## 开始之前 {#before}

- 已安装 docsvg 或其中一个包。参见[安装](installation.md)。
- 运行示例需要仓库的检出目录，其中包含 `samples/source/` 中的文件。

## 每种格式会变成什么 {#mapping}

| 输入 | 每个 SVG 对应 | 评级 | 说明 |
|---|---|---|---|
| `.pdf` | 一页 | A | 矢量内容、文本、图像、批注和表单字段，按原样显示 |
| `.pptx`、`.potx`、`.ppsx` | 一张幻灯片 | A | 形状、文本框、图片、表格和图表 |
| `.xlsx`、`.xlsm`、`.xltx` | 每个工作表打印出的一页 | A | 单元格文本、填充、边框、数字格式、合并单元格、重复的打印标题 |
| `.docx`、`.dotx` | 一页 | A | 段落样式、列表、表格、图像、页眉和页脚 |
| `.odt`、`.ods`、`.odp` | 一页、一个工作表或一张幻灯片 | A | OpenDocument；布局是近似的 |
| `.rtf` | 一页 | A | 文本和基本格式，排入页面 |
| `.doc`、`.ppt` | 一页 | C | 只有文本，排入 A4 页面 |

除了常见的 Transitional 形式，也能读取 Strict OOXML（ISO/IEC 29500 Strict）。

可以用示例文件试一试，它们是一家虚构公司的真实风格文档：

```bash
docsvg samples/source/sample.pptx --output out/deck        # 2 slides
docsvg samples/source/sample.xlsx --output out/workbook    # 4 printed pages
docsvg samples/source/sample.docx --output out/sow         # 2 pages
```

## PDF {#pdf}

每页都根据其自身的内容绘制：路径、文本、图像、裁剪、透明度和批注外观。文本保持为文本，逐个字形放置，因此可以搜索和选中。

- **大文件。** `-j 4`（在各语言绑定中为 `jobs`）最多同时绘制四页。页面仍按顺序输出。
- **精确的字形。** `--outline-embedded-pdf-text` 把使用嵌入字体的文本绘制为轮廓。这样页面在任何机器上都与 PDF 完全一致，但文本无法再被选中。
- **表单。** 已填写的字段按打印时的样子显示。密码字段会被遮盖。不会提交任何内容，也不会运行任何脚本。
- **需要密码才能打开的受保护文件**会因错误而被拒绝；docsvg 不会尝试绕过访问控制。
- **扫描的 PDF** 输出为其中包含的页面图像。docsvg 不做 OCR，因此没有可搜索的文本层。

```bash
docsvg contract.pdf --output out/contract -j 4
docsvg brochure.pdf --output out/print --outline-embedded-pdf-text
```

## PowerPoint {#pptx}

每张幻灯片变成一个 SVG，尺寸与幻灯片本身相同，16:9 时通常为 720 × 405 点。形状、填充、轮廓、图片、表格和文本框保持各自的位置。

简单的图表根据文件中缓存的数据绘制。媒体、动画、切换效果和演讲者备注不属于画面的一部分。

演示文稿很适合做缩略图。报告中的页面尺寸让你在图像加载之前就能完成排版：

```python
from document_svg import preview

deck = preview("quarterly-review.pptx")
for slide in deck["pages"]:
    print(slide["number"], slide["width_points"], "×", slide["height_points"])
```

## Excel {#xlsx}

工作簿会变成打印时得到的那些页面。每个工作表被拆分成多页，标记为打印标题的行会在每页顶部重复。单元格的值按其数字格式（货币、百分比、日期）显示，同时保留填充、边框、字体和合并单元格。

- 公式不会被重新计算。显示的是 Excel 随文件保存的值。
- 非常大的工作表可能产生很多页。`--max-pages` 限制页数，超出时转换失败，因此巨大的导出文件不会占满你的磁盘。
- 工作表上的图表、图片和批注可能被简化或省略，并给出警告。

## Word {#docx}

段落按照文档的页面尺寸、页边距、样式、列表、表格、图像、页眉和页脚排入页面。页码等域显示其值。

换行由 docsvg 而不是 Word 计算，因此一行可能在不同的词处断开，一页也可能早一行或晚一行结束。其他被近似处理的内容请查看报告。

## 旧格式 {#legacy}

`.doc`（Word 97–2007）和 `.ppt`（PowerPoint 97–2007）只读取其中的文本。文本排入 A4 页面，格式、图像和幻灯片版式都被省略。请把结果当作可阅读的文本预览，而不是文档的画面。要得到忠实的结果，请把文件另存为当前格式。

加密的旧格式文件会被拒绝。任何格式中的宏都不会被运行。

## 字体 {#fonts}

SVG 记录文档使用的字体名称，例如 Arial 或 Yu Gothic，由显示它的浏览器或查看器选择字体。在没有这些字体的机器上会使用相似的字体，因此文本可能比原文件略宽或略窄。

- 对于 Web 应用中的预览，这通常没有问题。布局来自文档，而不是字体。
- 当外观必须完全一致时（印刷校样、法律归档），请先转换为 PDF，再使用 `--outline-embedded-pdf-text`。
- 只要查看器有相应字体，日文、中文和韩文文本都能正常显示。所有常见的操作系统都有这些字体。

## 检查结果 {#checking}

报告中的每一页都有一个 `warnings` 列表。Office 文件通常很少产生警告；即使有，也多是某种图表类型无法绘制，或某种图像格式不受支持之类的情况。关于如何标记这些页面以供审阅，请参见[阅读转换报告](reports.md)。

## 注意事项 {#pitfalls}

> [!WARNING]
> **公式不会重新计算。** Excel 单元格显示的是 Excel 随文件保存的值。

> [!WARNING]
> **受密码保护的文件会被拒绝。** 需要密码才能打开的 PDF，以及加密的 `.doc` 或 `.ppt`，都会以错误失败。

> [!WARNING]
> **扫描的 PDF 没有文本层。** docsvg 不运行 OCR，因此无法搜索页面中的图像。

> [!WARNING]
> **Word 的换行可能不同。** docsvg 自行排版各行，因此某一行或某一页的断开位置可能与 Word 不同。

> [!WARNING]
> **`.doc` 和 `.ppt` 只得到文本。** 格式、图像和幻灯片版式会被省略。要得到忠实的结果，请把文件另存为当前格式。

> [!WARNING]
> **缺少字体会改变文本的宽度。** 当文档的字体未安装时，查看器会选择一种相似的字体。参见[字体](#fonts)。

## 相关页面 {#related}

- [阅读转换报告](reports.md): 标记带警告的页面以供审阅。
- [document-svg 的工作原理](concepts.md#tiers): A、B、C 评级的含义。
- [支持的格式](https://ryusui-hiro.github.io/document-svg/formats.html): 每种格式及其评级，可搜索。
- [常见问题](faq.md#fonts): 为什么文本看起来可能略有不同。
