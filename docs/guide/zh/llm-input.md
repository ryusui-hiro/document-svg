# Markdown、截图还是 SVG：怎样把文档交给 LLM

把幻灯片、表格或流程图交给语言模型，常见的有三种做法；这里用同一批文件逐一试过，比较每种做法保留了什么、花多少、什么时候该用。

模型打不开 `.pptx`、`.xlsx`、`.drawio` 或 `.dxf` 文件，总得先有一步把它变成文本或图片，而这一步保留了什么，决定了模型能回答什么。很多时候问题不在于“模型能不能读”，而在于“它会不会把对的数字配上对的标签”。

## 开始之前 {#before}

- 已安装 docsvg。见[安装](installation.md)。
- 仓库的检出副本，用来取 `samples/source/` 里的样例文件。
- 如要复现 Markdown 一列，需要 [MarkItDown](https://github.com/microsoft/markitdown)。下面的输出来自 MarkItDown 0.1.10 和从 `main` 构建的 docsvg 2.3.0。

## 用一张幻灯片试试 {#quick}

样例幻灯片第 2 页有四个指标、一张季度营收柱状图和三条要点：

![样例幻灯片第 2 页：四个指标、Q3 FY25 到 Q3 FY26 的营收柱状图和三条要点](https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0002.svg)

用三种方式取出同一页：

```bash
markitdown samples/source/sample.pptx                                   # Markdown
docsvg prompt samples/source/sample.pptx --mode text --pages 2          # 带位置的文本
docsvg prompt samples/source/sample.pptx --mode both --pages 2          # 文本，再加这一页的 SVG
```

导出的 Markdown 保留了所有文字，但柱子的数值和季度名称成了两份分开的列表，而且顺序相反：

```text
Quarterly revenue, $M

Key takeaways
48.2
Enterprise renewals drove 64% of new ARR; net revenue retention reached 118%.
Gross margin rose 2.1 pts after moving batch jobs to reserved compute.
Q4 focus: close the EMEA pipeline gap and launch Forecast Studio.
43.0
41.8

39.1
36.4

Q3 FY25
Q4 FY25
Q1 FY26
Q2 FY26
Q3 FY26
```

按顺序配对的模型会说 Q3 FY25 是 4,820 万美元，实际是 3,640 万美元。`docsvg prompt` 的每一行都以它在页面上的位置开头，即从左上角起以点为单位的 `(x, y)`，所以每个标签正上方的数值，`x` 几乎相同：

```text
(316.6, 228.3) 48.2
(252.6, 240.8) 43.0
(188.6, 243.7) 41.8
(124.6, 250.2) 39.1
(60.6, 256.6) 36.4
…
(53.9, 365) Q3 FY25
(117.9, 365) Q4 FY25
(181.9, 365) Q1 FY26
(245.9, 365) Q2 FY26
(309.9, 365) Q3 FY26
```

要点也保留了位置：它们从图表右侧的 `x = 432` 开始，不会混进图表里。

带删除线的文字用与 Markdown 相同的 `~~` 包住后传给模型，以免把被划掉的金额当成当前的值：`(160, 92) ~~1,200,000~~` 旁边是 `(220, 92) 1,350,000`。Word、PowerPoint 和 Excel 文档本身记录了删除线的范围，HTML（`<del>`、`<s>`、`<strike>`、`text-decoration: line-through`）和 Markdown（`~~…~~`）包括表格单元格（代码除外）也同样标记，并在图上画出删除线；PDF 中删除线是与文字分开的线条，当一条细横线（线条或填充的细条）在基线以上 0.1 到 0.5 em 处穿过文字、且两端距文字不超过 1 em 时，才视为删除线，因此下划线和表格线不会被算进去。

## 各自保留了什么 {#compare}

| | 导出 Markdown | 截图（PNG） | docsvg `--mode text` | docsvg `--mode both` |
|---|---|---|---|---|
| 准确的文字 | 有 | 从像素中读出 | 有 | 有 |
| 每段内容在哪里 | 没有 | 看得见，但不是数字 | 每行一个 `(x, y)` | 有，还有所有图形 |
| 图表数值与标签的对应 | 不可靠 | 取决于模型读得对不对 | 靠位置 | 靠位置和图形 |
| 颜色、图形、线条 | 没有 | 有 | 没有 | 有，以 SVG 形式 |
| 显示为 `71.4%` 的单元格 | `0.714004`（存储的值） | `71.4%` | `71.4%` | `71.4%` |
| 第 2 页的估算 token 数 | 约 200 | 1440 × 810 的图片约 1,550 | 约 360 | 约 2,400 |
| 不需要模型和 GPU | 是 | 需要渲染工具 | 是 | 是 |

Markdown 和 docsvg 的 token 数与 `docsvg prompt` 一样，按字符数除以 3 估算。图片一栏按 Claude 的“宽 × 高 ÷ 750”计算（[Vision](https://platform.claude.com/docs/en/build-with-claude/vision)），其他模型的算法不同。

## 在样例上测得的数字 {#measured}

用同样的方法估算每个样例文件的全部页面：

| 样例 | 导出 Markdown | docsvg `--mode text` | docsvg `--mode svg` |
|---|---|---|---|
| 带表格的 PDF，2 页 | 约 180 | 约 260 | 约 3,000 |
| PowerPoint，2 张幻灯片 | 约 270 | 约 470 | 约 2,600 |
| 带样式的 Word，2 页 | 约 1,200 | 约 1,700 | 约 23,500 |
| Excel 工作簿，5 个工作表 | 约 4,700 | 约 9,100 | 约 159,000 |
| draw.io，3 页 | 约 1,900（原样的文件 XML） | 约 360 | 约 2,500 |

有两点很明显：

- **带位置的文本和 Markdown 差不多，最多贵一倍。** 多出来的是坐标。表格最多，因为每个单元格都带着自己的位置；只用 `--pages` 发送需要的工作表。
- **SVG 最贵。** 只给图形要紧的页面附上，例如 `--mode both --pages 7`。

Markdown 转换工具遇到不认识的格式，会把文件原样当文本传过去。draw.io 图就是它的 XML，花的 token 是 docsvg 文本的五倍，却仍然说不清箭头指向哪个框。DXF 图纸则以原始的组码传过去。

## 选哪一种 {#choose}

| 你手上的是 | 用 |
|---|---|
| 长篇报告、合同或文章，要切块用于检索（RAG） | 专门为此做的 Markdown 转换工具，例如 MarkItDown、[Docling](https://github.com/docling-project/docling) 或 [Marker](https://github.com/datalab-to/marker) |
| 没有文字层的扫描件 | OCR 工具或能看图的模型；docsvg 会画出扫描件，但不识别文字 |
| 幻灯片、仪表盘、表格、表单：数字的含义取决于它旁边是什么 | `docsvg prompt --mode text` |
| 图形要紧的图表、平面图或流程图 | 只对这些页面用 `docsvg prompt --mode both`，颜色要紧时再加 PNG |
| 回答必须说明出处的问题 | `--mode outline` 和[有据回答的核验](grounded-answers.md)，让每条结论注明页码并加以核对 |
| 要模型为人画幻灯片或流程图 | 给 SVG 示例、收 SVG 回答，再用 [`docsvg check`](ai.md#check) 和 `docsvg reverse --editable` 变成 PowerPoint 或 draw.io |

这些可以组合使用。常见的做法是：所有页面都发文本，问题涉及的两页附上 SVG，给人看的那一页留一张 PNG。

## 让智能体自己选 {#agents}

装上 MCP 服务器后，Claude Code、Codex、GitHub Copilot 等智能体会自己选模式和页面，并在 token 上限处停下：

```bash
claude mcp add docsvg -- docsvg mcp
```

`read_pages` 工具返回与 `docsvg prompt` 相同的文本；`convert_document` 写出 SVG 页面，`render_svg` 在智能体需要看一眼时把一页画成 PNG。服务器只在启动时指定的文件夹里读写。基于 OpenAI Responses API 的应用也能使用同样的工具，见 [Responses API 指南](responses-api.md)。

## 注意事项 {#pitfalls}

> [!WARNING]
> 这里的 token 数都是估算：文本按字符数 ÷ 3，Claude 的图片按宽 × 高 ÷ 750。你所用模型的分词器会给出不同的数字，各家对图片的计数方式也不同。按成本做选择之前，请先用自己的文件比较。

> [!WARNING]
> 位置表示文字画在哪里，而不是它的含义。`x` 相同的两个数字通常在同一列，但模型仍可能配错；请让它引用所用的那一行，要紧时用[有据回答的核验](grounded-answers.md)核对。

> [!WARNING]
> 图片里的文字不会被读取。扫描的 PDF 或白板照片得到的是只有图片、没有文本行的页面，`docsvg prompt` 里没有可供模型引用的内容。

> [!WARNING]
> 转换有警告时，`docsvg prompt` 会把它们放在最前面的 `<warnings>` 标签里。请保留在提示词中：它们告诉模型哪些部分是近似的，比如用占位矩形代替的图形。

## 相关页面 {#related}

- [用于 AI 提示词的 SVG](ai.md): token 预算、few-shot 示例，以及检查模型写出的内容。
- [有据回答的核验](grounded-answers.md): 注明页码和原话的结论，不用模型即可核对。
- [审批幻灯片](approval-decks.md): 模型只负责排版，每个数字都来自你的数据。
- [从 OpenAI Responses API 使用 docsvg 的工具](responses-api.md): 在 OpenAI 的应用中使用同样的工具。
- [命令行](cli.md#ai): `docsvg prompt` 的所有选项。
