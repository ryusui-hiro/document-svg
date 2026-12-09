# 用于 AI 提示词的 SVG

docsvg 把文件的各个页面转换为 SVG，语言模型可以把它当作文本来阅读和模仿。

SVG 是文本。语言模型可以阅读、引用、比较和编写它。因此 docsvg 成了一座桥梁，连接人们使用的文件（幻灯片、电子表格、CAD 图纸、图表、扫描件）与无法打开这些文件的模型：转换一个文件，其页面就变成模型能理解的文本，包括每个形状的位置、颜色以及其中的文字。

本指南介绍三种用法：把文档交给模型阅读；把转换得到的 SVG 用作**少样本示例**，让模型按你自己的风格绘制新图；以及检查模型写出的内容。

## 开始之前 {#before}

- 已安装 docsvg。参见[安装](installation.md)。
- 一个用来接收提示词的模型。这些示例适用于任何当前模型。
- 运行少样本示例需要仓库的检出目录，其中包含 `samples/few-shot/`。

## 让 SVG 小到适合放进提示词 {#shrink}

转换得到的页面带有元数据和五位小数。删除模型不需要的部分：

```bash
docsvg process.bpmn --output out/process --no-metadata
docsvg transform out/process/page-0001.svg --output process.svg --minify --precision 1 --remove-metadata
```

对于下面的流程图，这会把约 12 KB 缩小到 9 KB，每张图大约 2,500–3,500 个 token。两个示例加一个请求，能轻松放进任何当前模型的上下文。

| 选项 | 在提示词中的效果 |
|---|---|
| `--precision 1` | 一位小数对于模型摆放形状来说仍然足够精细。 |
| `--remove-metadata` | 删除 `<metadata>`、`<desc>` 和 `data-*` 属性。 |
| `--minify` | 删除注释和缩进。 |
| `--monochrome` | 仅在颜色无关紧要时使用：它让示例更短、更统一。 |

## 为什么 SVG 适合放进提示词 {#why}

- **文字与布局并存。** 标签保留为文本（`<text>`），每个形状都有坐标。模型仅凭 SVG 就能回答“*Validate order* 之后是哪个方框？”。
- **多种来源，一种格式。** PowerPoint 幻灯片、draw.io 图表、BPMN 流程和 DXF 平面图都会变成同一类 SVG，因此一种提示词写法适用于所有这些来源。
- **模型可以模仿的风格。** 颜色、描边宽度、字体、圆角半径和箭头都以属性的形式写出。给模型看两三个示例，它就能精确地重现。图表的图片无法如此精确地传达这些信息。
- **可检查的输出。** 模型返回的也是 SVG，因此 docsvg 可以解析它、渲染为 PNG，并打包为 PowerPoint 或 draw.io。

## 示例：少样本流程图 {#few-shot}

仓库的 [`samples/few-shot/`](../../../samples/few-shot/) 文件夹包含一个完整、可重现的示例。

1. 两张流程图用 BPMN 编写，BPMN 是业务流程的标准表示法：[订单履行](../../../samples/source/sample.bpmn)和[发票审批](../../../samples/few-shot/source/invoice-approval.bpmn)。
2. docsvg 把每张图转换为 SVG，并按上述方法缩小。两者的输出采用同一套内部风格：绿色开始事件、蓝色圆角任务、黄色网关、红色结束事件、石板灰连接线。
3. 两个 SVG 作为示例放进[一个提示词](../../../samples/few-shot/prompt.md)，每个前面有一句对该流程的描述。提示词最后是对第三个流程“*退货处理*”的描述，该流程没有 BPMN 文件。
4. 模型（Claude）返回一个新的 SVG：[`return-handling.svg`](../../../samples/few-shot/response/return-handling.svg)。

| 示例 1（来自 docsvg） | 示例 2（来自 docsvg） | 回答（由模型编写） |
|---|---|---|
| ![订单履行](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/order-fulfillment.svg) | ![发票审批](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/invoice-approval.svg) | ![退货处理](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/return-handling.svg) |

回答使用了与示例相同的页面、形状、颜色、字体和箭头，而这些都没有明确告诉模型：风格由示例传达。结构则是新的：四个步骤而不是两个，被拒收的物品沿右侧绕行到达结束事件，且不与其标签交叉。

提示词的结构如下：

```text
System: You draw business process diagrams as SVG in our house style. Use the same page size,
shapes, colours, stroke widths, fonts and arrowheads as the examples. Answer with one complete
SVG document and nothing else.

User: Draw the order fulfillment process. An order is received and validated. ...
Assistant: <svg ...>…</svg>

User: Draw the invoice approval process. An invoice is received and checked. ...
Assistant: <svg ...>…</svg>

User: Draw the return handling process. A return is requested, then the item is received and
inspected. A gateway asks "Item OK?": yes refunds the customer, no sends the item back. Both end
at "Closed".
```

`python3 scripts/make_samples.py` 会根据 BPMN 文件重新生成示例和提示词，并检查回答能否被解析和渲染。

### 少样本 SVG 的建议 {#tips}

- **同一风格的两三个示例**比一个很长的示例更有效。选择使用了你希望回答中出现的形状的示例。
- **用一两句话描述每个示例**，用词与你的请求保持一致。模型会学到从文字到形状的对应关系。
- **固定页面。** 每个示例使用相同的 `viewBox` 和页面尺寸，使模型保持比例。
- **缩小，但保留 id。** `bpmn-shape-Validate_Order` 这样的 id 告诉模型每个元素是什么；`--remove-metadata` 会保留它们。
- **只要求输出 SVG**，然后在使用前检查它（见下一节）。

## 检查模型写出的内容 {#check}

```bash
docsvg transform answer.svg --output checked.svg          # fails if it is not well-formed SVG
docsvg reverse answer.svg --output answer.png              # look at it
docsvg reverse answer.svg --output answer.pptx             # hand it to people who use PowerPoint
docsvg reverse answer.svg --output answer.drawio           # keep editing it in draw.io
```

与任何不是你自己编写的 SVG 一样，只通过 `<img>` 向人展示模型生成的 SVG（[原因](web.md#safety)）。

## 把文档交给模型阅读 {#read}

要就幻灯片、电子表格或图纸提问，先转换它，再把页面放进提示词：

```python
from document_svg import preview, transform

result = preview("q3-review.pptx", max_pages=20)
pages = [transform(p["svg"], minify=True, precision=1, remove_metadata=True) for p in result["pages"]]
prompt = "Here are the slides of our Q3 review as SVG, one per page.\n\n" + "\n\n".join(
    f"<page number=\"{i}\">\n{svg}\n</page>" for i, svg in enumerate(pages, start=1)
)
prompt += "\n\nWhich slide shows the revenue by region, and which region grew most?"
```

对于很长的文档，只发送需要的页面，或只发送文本：在 Rust 中，`convert_bytes` 会提供每个页面的文本片段及其位置。

## 让助手运行 docsvg {#assistants}

Claude Code 和 Codex 插件会教助手自己运行 `docsvg`、读取 `conversion.json`，并说明哪些内容被近似处理。按[安装](installation.md#assistants)中的方法安装它们。它们遵循的规则见 [AI 代理](https://ryusui-hiro.github.io/document-svg/ai.html)页面，面向语言模型的摘要见 [`llms.txt`](https://ryusui-hiro.github.io/document-svg/llms.txt)。

## 注意事项 {#pitfalls}

> [!WARNING]
> **只通过 `<img>` 展示模型生成的 SVG。** 模型写出的 SVG 不是你自己编写的。参见[原因](web.md#safety)。

> [!WARNING]
> **使用之前先检查回答。** `docsvg transform` 遇到格式不正确的 SVG 会失败，参见[检查模型写出的内容](#check)。

> [!WARNING]
> **缩小，但保留 id。** `bpmn-shape-Validate_Order` 这样的 id 告诉模型每个元素是什么。`--remove-metadata` 会保留它们。

> [!WARNING]
> **长文档放不下。** 对于很长的文档，只发送需要的页面，或只发送文本，而不是发送全部页面。

## 相关页面 {#related}

- [图表](diagrams.md): BPMN、draw.io 和 Mermaid，即少样本示例的来源。
- [命令行](cli.md#transform): 整理和缩小 SVG 的所有方法。
- [AI 代理](https://ryusui-hiro.github.io/document-svg/ai.html): Claude Code 和 Codex 插件遵循的规则。
- [llms.txt](https://ryusui-hiro.github.io/document-svg/llms.txt): 面向语言模型的 document-svg 摘要。
