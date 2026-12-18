# 用于 AI 提示词的 SVG

docsvg 把文件的各个页面转换为 SVG，语言模型可以把它当作文本来阅读和模仿。

SVG 是文本。语言模型可以阅读、引用、比较和编写它。因此 docsvg 成了一座桥梁，连接人们使用的文件（幻灯片、电子表格、CAD 图纸、图表、扫描件）与无法打开这些文件的模型：转换一个文件，其页面就变成模型能理解的文本，包括每个形状的位置、颜色以及其中的文字。

本指南介绍如何在令牌预算内把文档交给模型阅读；如何把转换得到的 SVG 用作**少样本示例**，让模型按你自己的风格绘制新图；如何检查模型写出的内容；以及如何通过 docsvg 的 MCP 服务器，把这些工作全部交给 Claude Code、Codex 或 GitHub Copilot 等代理。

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

## SVG 能给模型什么，不能给什么 {#why}

- **准确的文字及其在页面上的位置。** 标签以带坐标的文本保留下来，模型无需 OCR 猜测字符，就能引用数字、区分表格各列，并说出答案位于第 3 页的哪里。
- **多种来源变成同一种格式。** PowerPoint 幻灯片、draw.io 图、BPMN 流程和 DXF 平面图都会变成同一种 SVG，一种提示词、一个代理工具就能处理全部。
- **可以模仿的风格。** 颜色、线宽、字体、圆角和箭头都写成了属性，两三个示例就能让模型准确学会你们的风格。
- **可以检查的输出。** 模型写回的也是 SVG：docsvg 可以检查它、绘制它，并打包成 PowerPoint 或 draw.io。
- **不能代替图片。** 研究基准表明，针对较长的 SVG 提出"看起来怎样"的问题时，模型的表现不如直接看同一张图片，而且 SVG 越长越差（[VGBench](https://arxiv.org/abs/2407.10972)、[SVGenius](https://arxiv.org/abs/2506.03139)）。先发送文本；需要结构时加上 SVG；外观重要时再附上 PNG。

## 使用场景 {#use-cases}

| 你想要 | 发给模型的内容 | 使用 |
|---|---|---|
| 就 60 页幻灯片或长篇报告提问，并知道每个答案所在的页面和位置 | 按页带位置的文本，在令牌预算之内 | `docsvg prompt deck.pptx --mode text --max-tokens 30000` |
| 比较电子表格或合同的两个版本 | 两个版本的文本并排 | `docsvg prompt v1.xlsx --mode text`，v2 同样 |
| 询问图表、平面图或流程图 | 只发送那一页的文本和 SVG；颜色或形状重要时再加 PNG | `docsvg prompt report.pdf --pages 7 --mode both` |
| 按你们的风格画一张新图 | 两三张转换好的图作为示例 | [少样本示例](#few-shot) |
| 修改现有图中的标签或增加一个步骤 | 图的 SVG 和要做的修改；局部编辑正是模型最擅长的 | `docsvg prompt flow.drawio --mode svg`，然后 `docsvg check` |
| 确认模型写的 SVG 可以使用 | 检查并绘制它的回答，再把结果交回模型 | `docsvg check answer.svg --png answer.png` |
| 读取、检查或展示用代码表达动作和声音的 SVG（Qwen-SVG 风格） | 文字、画面和一行 media 摘要，不含音频系数 | [代码即媒体](#code-media) |
| 修正从图片描摹的图，或让编辑只改要求的部件 | 与图片比较的分数，以及按 id 的改动 | [形成闭环](#feedback) |
| 让代理在你的仓库里完成以上全部工作 | 无需手工操作：代理调用 docsvg 的工具 | [代理](#assistants) |

用 `docsvg prompt` 测量仓库示例得到的用量（令牌数按字符数 ÷ 3 估算）：

| 示例（各 2 页） | `--mode text` | `--mode svg` | `--mode both` |
|---|---|---|---|
| 带表格的 PDF | 约 260 | 约 2,900 | 约 3,100 |
| 带图表的 PowerPoint | 约 470 | 约 2,600 | 约 3,000 |
| 带格式的 Word 文档 | 约 1,700 | 约 23,500 | 约 25,200 |

这里文本只需 SVG 的 1/5 到 1/14，所以先从 `--mode text` 开始。页面图片的用量则由尺寸决定（Claude 对标准图片最多约 1,600 个令牌，参见 [Vision](https://platform.claude.com/docs/en/build-with-claude/vision)），但其中的文字要从像素中识别，而不是准确给出。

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

对于幻灯片，示例也可以是转换为 SVG 的公司幻灯片；幻灯片不能外传时，只发送从中读出的颜色和字体。`docsvg compose deck` 把每页的示例、起始页和数据字段交给模型，数字取自数据而不是模型。见[审批幻灯片](approval-decks.md)。

## 检查模型写出的内容 {#check}

生成的 SVG 出错的方式大体固定：标签比框长、标签互相重叠、图形放到了页面外、标记无法解析，偶尔还会带脚本。`docsvg check` 会找出这些问题并绘制结果：

```bash
docsvg check answer.svg --png answer.png
```

```text
answer.svg: text-overflow: text at (390, 253) runs about 30 units past the edge of its box [Send item back]
```

退出状态 0 表示没有发现问题，1 表示有发现，2 表示有文件无法读取或绘制。文字宽度是根据字号估算的，所以发现的问题只是"值得查看的地方"：请打开 PNG 判断。下面的循环很有效：

1. 模型写出 SVG。
2. 运行 `docsvg check answer.svg --png answer.png --json`。
3. 把发现的问题和 PNG 交回模型，让它只修正图片能证实的问题。
4. 重复，最多三次。

`<use>` 按它实际绘制的位置检查：它引用的图形、组、symbol 或嵌套 `<svg>`，放在该元素自身坐标加上 use 的 `x` 和 `y` 的位置，并套用 use 及其祖先的变换。引用文件中不存在的 id、或绕回自身的 use 什么也不画，报告为 `broken-reference`；引用其他文件的 use 是 `external-reference`，不会去获取。

用属性或 `style` 中的 `display="none"` 隐藏的部分不会被绘制，因此不参与重叠、溢出和页面外的检查；其中的脚本、链接和标记仍会检查。样式表设置了 `display` 时的 `display` 属性、样式表含 `!important` 规则时的内联样式，以及由动画改变的 `display`，都不视为隐藏。

在会动的文件中，两行重叠绘制的文字只有在各自 `<text>` 元素（或包住它的组）上的 SMIL、CSS 动画所决定的显示时间互不相交时才不报告；一个结束时另一个开始也算不相交。没有时间设定的行、有一段时间同时显示的行，以及时间设定无法跟踪的行（以事件或另一动画的结束作为 `begin`、`min`、`max`、样条、无法应用的 CSS 选择器）都会报告。字幕按元素而不是按文字区分，脚本从不执行。

然后交付结果：

```bash
docsvg reverse answer.svg --output answer.pptx    # 给使用 PowerPoint 的人
docsvg reverse answer.svg --output answer.drawio  # 在 draw.io 中继续编辑
```

向他人展示模型写出的 SVG 时，与任何不是你自己编写的 SVG 一样，只通过 `<img>` 展示（[原因](web.md#safety)）。

## 把文档交给模型阅读 {#read}

`docsvg prompt` 会转换文件，并把各页写成可以直接放进提示词的形式：

```bash
docsvg prompt q3-review.pptx --mode text --max-tokens 20000 > pages.txt
```

```text
<document source="q3-review.pptx" format="pptx" pages="2">
<page number="2" width="720" height="405">
<text>
(36, 58) Q3 at a glance: record quarter, margin up
(48, 101) REVENUE
(213, 101) YOY GROWTH
(48, 130.8) $48.2M
(213, 130.8) +32.4%
…
</text>
</page>
</document>
```

- 每行是 `(x, y) 文本`，单位为页面单位，原点在左上角，按阅读顺序排列。有了位置，模型就能分清表格的列和标题，并说明答案来自哪里。
- `--mode both` 在文本之后加入压缩过的页面 SVG；`--mode svg` 只发送 SVG。请用于图形重要的页面。
- `--pages 1,3-5` 选择页面。`--max-tokens N` 在估算值超过 N 之前停止；放不下的页面写在 `<omitted>` 标签中，不会被截断成半页。
- `--format markdown` 或 `--format json` 把同样的页面写成其他提示词格式，或供你自己的代码使用。
- 输入可以是 docsvg 能转换的文件、页面文件夹、库条目文件夹（`docsvg library path ID`）或单个 SVG。转换警告放在开头的 `<warnings>` 标签中：请告诉模型这些页面是近似的。整个文档的警告在前，随后是所发送页面的警告，并标明页码（`Page 3: …`，按指定的页面顺序，每页一次）；未发送的页面不加入警告，警告也计入 `--max-tokens` 的估算。

在 Python 中，可以用 `preview()` 和 `transform()` 手动构建同样的内容：

```python
from document_svg import preview, transform

result = preview("q3-review.pptx", max_pages=20)
pages = [transform(p["svg"], minify=True, precision=1, remove_metadata=True) for p in result["pages"]]
```

### 让模型给出带依据的回答 {#grounded}

要把回答与文档核对，而不是直接相信它，请要求模型给出带位置的主张，并允许“文档中没有记载”作为回答：

```bash
docsvg prompt estimate.pdf --mode outline --format json > pages.json
docsvg annotate answer-schema --strict > grounded-answer.strict.schema.json
```

```text
只依据下面的页面回答，返回符合 schema 的 JSON。
把回答拆成主张。每条主张写上给出的页码，把页面上的原文照抄到 quote.exact，
原文在表格单元格中时同时写上 outline 中的元素 id。如果页面无法回答该问题，
返回 answerStatus "not_in_document"，不写任何主张。
```

然后 `docsvg annotate verify-answer answer.json --input estimate.pdf`（或只读的 `verify_answer` 工具）逐一查找每条引用，剔除找不到的；参见[有据回答的核验](grounded-answers.md)。`supported` 表示引用的原文在所引位置存在，不表示主张正确。

要把两个模型的回答或标注放在一起看，`docsvg annotate compare a.json b.json --input estimate.pdf`（或只读的 `compare_annotations` 工具）按位置建立对应，只显示存在分歧或只有一方提到的地方；不按多数表决。参见[多个模型标注的比对](model-comparison.md)。

对于会议录像中针对资料提出的意见，让读视频的模型按 `docsvg annotate import-remarks --schema` 输出的格式返回意见候选，再用 `docsvg annotate import-remarks remarks.json --frames frames.json --input deck.pptx` 导入：每条意见的页面通过比较录像帧与各页面来决定，位置由引文决定，无法确定的连同原因保留。模型的页码只用于对照，所有标注都需要审阅。参见[把会议录像中的意见变成标注](meeting-remarks.md)。

对于巡检中拍摄的仪表，`docsvg binding video-question binding.json --recording round.mp4` 写出给读视频模型的提问（只有位号和单位，从不给正常范围），`docsvg binding import-video` 把模型的回答变成 `docsvg binding evaluate` 读取的观测：所有值都是推定（inferred），依据是录像的 SHA-256 和秒数，声音作为备注保留。参见[从巡检视频读取](bindings.md#video)。

## 代理：Claude Code、Codex 和 GitHub Copilot {#assistants}

`docsvg mcp` 是一个 [Model Context Protocol](https://modelcontextprotocol.io/) 服务器。连接它的代理可以使用以下工具：

| 工具 | 代理用它做什么 |
|---|---|
| `library_search` | 按标题、标签或文件名查找已经转换过的文档 |
| `convert_document` | 把文件转换进[库](library.md)，已有时直接复用 |
| `read_pages` | 在令牌预算内，以带位置的文本或附带 SVG 的形式读取页面 |
| `check_svg` | 像 `docsvg check` 一样检查自己写出的 SVG |
| `render_svg` | 把 SVG 绘制成 PNG 图片并查看 |
| `compose_visual` | 根据[可视化规格](compose.md)把图绘制为 SVG、PNG、PDF 和 PPTX，并说明每种格式中哪些部分仍可编辑 |
| `workspace_render`、`workspace_query`、`workspace_apply` | 查看场景、精确测量，并在读取到的 revision 上修改；不覆盖而是返回冲突：参见[可视化工作区](workspace.md) |
| `render_template` | 把 CSV 或 JSON 的行填入[制作模板](templates.md)，按每个渠道的尺寸绘制所有记录，并在清单中写明每个输出缺了什么、哪些仍可编辑 |
| `condition_export`、`condition_composite` | 把 SVG 版式变成供图像生成模型使用的轮廓、蒙版和 ID 蒙版图像，并把受保护的文字和标志放回生成结果上：参见[把版式用作图像生成的条件](conditions.md) |
| `read_motion_video` | 把会动的 SVG 作为视频供模型读取，由模型选择秒数、帧率、尺寸和裁剪：返回帧、区间声音和记录，并把带时间的发现保存为标注，只读：参见[把 SVG 动效作为视频给模型看](video-read.md) |
| `layered_asset` | 检查、预览、编辑、取出部件并导出拆成图层的图片，报告哪些图层仍是图片：见[由图片生成分层素材](layered.md) |
| `fabricate_profile` | 以真实单位根据 SVG 或 DXF 的轮廓制作带通孔的板，并读回文件检查；参见[制作](fabrication.md) |
| `simtest` | 在运行前检查仿真测试契约，用内置的伪运动学适配器运行，或判定已记录的轨迹（只读）；参见[由图纸生成仿真测试](simtest.md) |
| `counterexample` | 检查反例规格，或在内存中生成用例并用内置伪适配器判定（只读）；参见[由图纸生成反例](counterexample.md) |
| `firmware_trace` | 把一次运行的 SVG 元素、动作日志和固件指令跟踪联系起来，回答元素、作业、时间和代码查询（只读）；拒绝其他图纸版本或构建；参见[图纸元素与固件跟踪](firmware-trace.md) |
| `kernel_eval` | 在内存中运行 kernel 评估计划、比较两个 kernel 或导入外部测量 trace（只读）；参见[kernel 的质量与成本](kernel-eval.md) |
| `validate_action_sketch` | 检查画在相机画面上的动作草图，把编辑过的叠加图 SVG 读回为补丁，并预览会交给策略的内容（只读；不运行模型）；参见[面向机器人策略的动作草图](action-sketches.md) |
| `spatial_map` | 把经过标定的 SVG 或 DXF 平面图转换为 Nav2 占用栅格地图、禁行掩码和区域文件并读回；没有标定时拒绝；参见[从平面图到机器人地图](spatial.md) |
| `plan_work` | 根据 SVG 为已校准的双轴机器计划绘制与拍摄作业，并对照机器检查，不发送也不写入任何内容；参见[作业计划](work-plans.md) |
| `capabilities` | 列出服务器或其他运行环境能做什么，以及其余功能缺失的原因 |
| `index_document`、`validate_annotations`、`resolve_annotations`、`hit_test`、`draw_annotations`、`reanchor_annotations` | 指向页面的部分，不用模型检查标注：参见[锚点与标注](annotations.md) |
| `verify_answer` | 在文档上逐条核验模型的有据回答（所引的页、原文、元素、矩形、数值），剔除找不到的依据，只读；supported 表示引文存在，不表示主张正确：参见[有据回答的核验](grounded-answers.md) |
| `compare_annotations` | 按文档上的位置对应多个模型的 sidecar 或有据回答，分为一致、分歧、仅部分输入有、无法解析和单独列出（其他版本），并保留谁说了什么；只有分歧和单方面的发现进入人的审阅队列，只读：参见[多个模型标注的比对](model-comparison.md) |
| `evaluate_bindings` | 在 binding 文档指定的设备图元素上显示记录的现场观测，把过旧、缺失、无法读取、单位不符和未解析的测点与数值区分开，并列出重新观测请求：参见[在设备图上显示现场观测](bindings.md) |
| `read_session`、`validate_session` | 读取并检查应用在查看器周围保存的会话，在副本上试运行命令而不写入：参见[标注会话](sessions.md) |
| `web_page` | 根据文档的一页生成响应式网页，并把结构和未解决的项目写入 `web.json` |
| `validate_recipe`、`plan_recipe` | 检查检查配方，并不用模型以试运行方式计划：参见[检查配方](inspection-recipes.md) |
| `validate_work_card` | 检查机器人作业卡，以及每一步的依据在当前文档上是否仍能解析；不向机器人发送任何东西：参见[机器人作业卡](work-cards.md) |

服务器只在它启动时所在的文件夹（或用 `--root` 指定的文件夹）和库中读写：代理调用工具时不会每次都征求你的同意，所以这些范围之外的路径会被拒绝。各代理的连接方法见[安装](installation.md#assistants)。

对于调用 OpenAI Responses API 的应用，`docsvg mcp --transport responses` 把同样的工具作为函数工具提供，并在你的电脑上执行每次调用；`--transport http` 则在 `127.0.0.1` 上以 Streamable HTTP 并配合 Bearer 令牌提供它们。在这些方式下，应用放进请求的内容会发送给 OpenAI：默认只有只读工具、每个结果的文字（`read_pages` 在估计 20,000 个 token 处停止，桥接每个输出最多 100,000 个），不发送图片和声音，并先向应用报告每个输出的估计 token 数、页数和图片。默认仍是标准输入输出。参见 [Responses API](responses-api.md)。

连接之后，可以这样请代理做事：

- "阅读 `docs/specs/` 中的规格说明，列出所有提到延迟的需求，并注明所在页。"
- "`q3-review.pptx` 中哪一页展示了按地区的收入？哪个地区增长最多？"
- "重画 `flow.drawio`，把审批步骤放在评审之后，检查后给我看图片。"
- "按 `diagrams/` 的风格把我们的部署画成 SVG，检查后打包成 PowerPoint。"

Claude Code 插件还提供 `/document-svg:prompt` 和 `/document-svg:check`，插件的技能会告诉代理何时使用哪个命令。插件遵循的规则见 [AI 代理](https://ryusui-hiro.github.io/document-svg/ai.html)页面，面向语言模型的摘要见 [`llms.txt`](https://ryusui-hiro.github.io/document-svg/llms.txt)。

## 会动会说话的 SVG：代码即媒体 {#code-media}

[Qwen-SVG](https://github.com/QwenLM/Qwen-SVG)（Qwen 团队，2026 年 12 月）把"SVG 作为模型的语言"更进一步：一个 SVG 文件同时包含画面、动作、文字和声音，全部是人能读、能改的代码。

| Qwen-SVG 中的角色 | 写法 | docsvg 的处理 |
|---|---|---|
| CodeImage：形状与颜色 | `<path>`、`<linearGradient>`、按部件分的 `<g>` | 统计图形、渐变和有名称的组，并绘制 |
| CodeVideo：动作 | `<animateTransform>`、CSS `@keyframes` | 说明动多久、是否循环 |
| CodeLanguage：文字 | 字幕用 `<text>`，笔画用 `<path>` | 带位置读取文字；各自的文字从不同时显示的字幕不算重叠 |
| CodeAudio：声音 | `<cosine at="9.536s" gainOffsetDb="-20" bins="50:-9"/>` 窗口和 `<band>` 噪声，由文件内的脚本播放 | 统计窗口数量和时间范围，检查属性，并在提示词中省略系数 |

截至 2026 年 12 月，Qwen-SVG 仓库只公开了论文和示例：没有模型权重、没有运行代码、也没有许可证。docsvg 不生成这类文件，它负责模型写出文件前后的环节：

```bash
docsvg check scene.svg --at 3.5 --png late.png
```

```text
scene.svg: media: moves for 5.0 s (loops) with 0 animation element(s) and 3 @keyframes rule(s); 61 audio window(s), 0.3-2.2 s (16000 Hz, 32 ms hop, 5.0 s declared), with no script to play them; a PNG, PDF or Office copy is one still frame with no sound
scene.svg: caption-audio: the caption shown 2.5-4.8 s has no sound above -45 dBFS in the decoded audio: if it is dialogue, its sound is missing or out of step [Ships can find the harbour now.]
drew late.png as the frame at 3.5 s, without its scripts and audio
```

- **让模型编辑之前。** `docsvg prompt scene.svg --mode both` 给模型文字、画面和一行 `<media>`，并省略音频系数：它们占文件的大部分，作为文本读没有意义。用 `--keep-audio` 保留它们。
- **模型写完之后。** `docsvg check` 按 Qwen-SVG 技术报告中的结构读取音频：`<audio profile="mdct-r16000-h512-q9-…" rate samples>` 元素；最多 16 帧的 `<g at gainDb>` 分段；`<cosine at gainOffsetDb bins>` 帧，其 `at` 落在跳步网格上（16 kHz 时为 32 ms），`bins` 是 `52:-3,8,7` 这样的序列（起始频点加最多 16 个系数，q9 规格下为 -9 到 9）；以及 `<band lo hi knots="时间:dB …">` 噪声包络。不符合这一结构的报告为 `audio-code`。覆盖元素 `transform` 的 CSS 动画、因缺少 `transform-origin` 而绕页面左上角旋转的动画、以及一个元素上两个 transform 动画，分别报告为 `animation-transform`、`animation-origin` 和 `animation-conflict`。`--png` 绘制 `--at` 秒（默认为开头）的画面，让模型看到自己画了什么。
- **改一句台词时。** 字幕 `<text>` 和那段时间的音频窗口必须一起改。`docsvg prompt` 在 `<timeline>` 中列出每条字幕及其显示的秒数，`docsvg check` 把显示期间解码声音为静音的字幕报告为 `caption-audio`。模型能改字幕，但不能靠手改系数写出声音：请重新生成那几秒的音频。
- **给人看时。** 声音需要文件里的脚本，只有单独打开 SVG 或在沙箱化的 `<iframe>` 中才会播放，绝不要内联。通过 `<img>` 显示时没有声音也不会动，这是展示模型所写 SVG 的安全方式。
- **交给别人时。** `docsvg reverse` 以及任何 PNG、PDF、Office 副本都只保留一帧静止画面。要保留动作和声音，请保留 SVG。

这些命令适用于任何用 SMIL 或 CSS 做动画的 SVG，不只是 Qwen-SVG 的输出。面向智能体时，MCP 工具 `read_pages`（带 `keep_audio`）、`check_svg`、`render_svg`（带 `at`）和 `play_media` 做同样的事。

要为静态 SVG 添加绑定到元素 ID 的动效，并导出为动画 SVG 或 Lottie，请参阅 [SVG 素材动效](motion.md)。要把生成的图片变成可编辑、可导出的图层，请参阅[由图片生成分层素材](layered.md)。

### 不用浏览器回放 {#media-playback}

`docsvg media` 做浏览器和文件内脚本会做的事，但不运行脚本：按 Qwen-SVG 报告描述的方式把 `<cosine>` 和 `<band>` 代码解码成声音（正弦窗 MDCT、系数乘以 `10^(gain/20)·(q/9)²`、相邻帧错开一个跳步叠加、在节点之间插值的频带噪声），并在任意秒数套用 SMIL `<set>`、`<animate>`、`<animateTransform>` 和 CSS `@keyframes`（时间函数、`steps()`、延迟、方向和填充模式）后绘制画面。

```bash
docsvg media scene.svg --wav scene.wav --frames frames --at 1,3.5
```

```text
scene.svg: moves for 5.0 s (loops) with 0 animation element(s) and 3 @keyframes rule(s); 61 audio window(s), 0.3-2.2 s (16000 Hz, 32 ms hop, 5.0 s declared), with no script to play them
scene.svg: caption 0.22-2.22 s: The lamp is lit.
scene.svg: caption 2.52-4.82 s: Ships can find the harbour now.
scene.svg: sound 5.00 s at 16000 Hz, 61 frame(s), 183 coefficient(s), 0 band(s); heard at 0.20-2.25 s
wrote scene.wav
drew 2 frame(s) in frames
```

- `--wav FILE` 把声音写成 16 位单声道 WAV，让人能听到模型写出的声音。`--no-background` 去掉频带噪声。报告没有公开其随机序列，所以噪声在每个频带的响度正确，但采样与文件自带解码器的不同。
- `--frames DIR` 配合 `--at 1,3.5` 或 `--every 0.5` 绘制 PNG 帧（最多 600 张）。`docsvg check --at 秒数` 配合 `--png` 绘制某一时刻。
- `caption-audio` 现在会"听"：字幕显示期间解码后的声音没有超过 -45 dBFS 时才报告，而不只是看那段时间有没有写窗口。
- `--json` 给出字幕、能听到声音的时间段、音频代码中的问题，以及未回放内容的说明，例如 `animateMotion`、`begin="click"` 或带伪类的 CSS 选择器。

通过 MCP，`play_media` 返回同样的列表、最多 8 个时刻的帧图像，加上 `audio` 时还返回最长 60 秒的 WAV 声音；`render_svg` 接受 `at`。`docsvg prompt` 在 `<media>` 行中加上能听到声音的时间段。如果模型要自己选择秒数、帧率、尺寸和裁剪并听某个区间的声音，`docsvg motion read` 和 `read_motion_video` 工具会以不经编码的视频回答：参见[把 SVG 动效作为视频给模型看](video-read.md)。

### check 在文件内部检查什么 {#media-security}

模型写的 SVG 是不可信输入。除了脚本、事件处理器和外部链接，`docsvg check` 还报告：

- 声明实体的 DOCTYPE（`active-content`）和 `<?xml-stylesheet?>` 指令；
- 样式表和 style 属性中指向其他文件的 `@import` 与 `url()`，以及其中的 `javascript:` 或 `expression()`；
- `<foreignObject>`、`<iframe>`、`<object>`、`<embed>`，把 `href` 改成 `javascript:` 的 `<animate>` 或 `<set>`，以及 `xml:base`；
- `<video>`、`<iframe>`、`<object>`、`<embed>` 和 HTML `<audio src>` 报告为 `embedded-media`：只有把 SVG 作为 HTML 内联显示时才会播放；
- 内容与声称的类型不符、base64 或百分号编码有误、超过 16 MiB、或宽高超过 16,384 像素的 `data:` 图像（`embedded-image`），SVG 数据图像会再检查其内部；
- 元素尚未闭合就结束的文件（`malformed`）和重复使用的 id（`duplicate-id`）。

`check --before` 还会把没有 id 的部分内部的修改算到最近的有 id 的部分（没有则算到整个文档），因此模型无法靠修改无名子元素绕过 `--allow`。

## 形成闭环：比较、大纲、限定编集范围 {#feedback}

SVG 生成研究反复发现三件事：模型看到自己画的图和目标图并排时、能给要改的部件命名时、以及没让它改的部分保持原样时，效果更好。docsvg 不需要自带模型就能做到这三点。

### 与图片比较打分 {#reference}

从图片描摹或重画的 SVG，与原图比较：

```bash
docsvg check answer.svg --reference target.png --diff diff.png
```

```text
answer.svg: similarity to target.png: pixels 0.971, structure 0.956, edges 0.744 at 320 x 180; the SVG is about 527 tokens; differences in red in diff.png
```

- **pixels**：1 减去平均颜色差。目标接近单色时，空白的图也会得高分，此时不可靠，docsvg 会附上提示。
- **structure**：按 8 × 8 块计算的 SSIM，看形状和对比度多于精确的颜色。
- **edges**：轮廓吻合的程度，不看填充。部件位置错误最先体现在这里。
- **tokens**：SVG 的大小。基于渲染的训练会惩罚过长的代码，你也应该如此。

`diff.png` 把目标调淡，用红色标出差异，让模型只修正出错的部件。通过 MCP 时，给 `render_svg` 传 `reference` 会返回绘图、差异图和分数。画、比、改通常两轮左右就够了。

### 部件地图 {#outline}

`docsvg prompt FILE --mode outline` 不发送绘图，而是发送文字，以及所有带 id 元素的大纲：按文件中的嵌套排列，附带各自在页面上的框：

```text
<outline>
rect#background [0, 0, 320, 180]
g#kite [135, 30, 185, 165] 2 shape(s)
  path#kite-sail [135, 30, 185, 100]
  path#kite-tail [156, 100, 169, 165]
g#captions [160, 170, 160, 170] 2 text(s)
</outline>
```

这样说"把 `kite-tail` 向左移 10"，就点名了一个元素，也说明了它的位置。按 id 请模型修改，然后只发送它需要的部件的 SVG。

### 把编辑限定在要求的范围内 {#edits}

```bash
docsvg check edited.svg --before original.svg --allow kite-sail
```

```text
edited.svg: unexpected-edit: kite-tail changed (stroke) but was not to be edited [kite-tail]
edited.svg: edits since original.svg: changed kite-sail (fill), kite-tail (stroke); 5 unchanged
```

元素按 ID 匹配。没有 ID 的路径或字幕 `tspan` 的改动计入最近的有 ID 祖先；有自己 ID 的子元素单独检查。这是源代码比较，不能证明其它区域的像素不变：所有有 ID 元素之外的改动记为 `(document)`，但共享样式和命名元素的绘制顺序仍可能改变显示效果。需要保护外观时，请同时加上 `--protect`（见下一节）。如果 SVG 格式有误或 ID 重复，比较结果为未验证，不能把空的改动列表视为通过。不加 `--allow` 时只列出改动。通过 MCP 时，`check_svg` 接受 `before_svg` 或 `before_path`，以及 `allow`。

### 检查编辑范围之外的像素 {#protect}

```bash
docsvg check edited.svg --before original.svg --protect --approve 190,190,110,60
```

```text
edited.svg: protected-change: 128 of 255544 protected pixel(s) changed outside the approved regions, within 20,80,40,8
edited.svg: edits since original.svg: changed art (content), balloon (content); 0 unchanged
edited.svg: protected render check against original.svg: changed: 128 of 255544 protected pixel(s) changed within 20,80,40,8 (tolerance 0)
edited.svg: requested change: 140 of 6600 approved pixel(s) changed within 280,200,4,35
```

`--protect` 用与 `--png` 相同的渲染器，以相同的页面大小和缩放绘制两个文件（不运行脚本，也不读取外部内容），并统计 `--approve` 矩形之外改变的像素。矩形按 SVG 的 `viewBox` 单位写成 `x,y,宽,高`，与 `--mode outline` 给出的框使用同一单位；重复 `--approve` 可指定多个区域，省略则保护整个页面。矩形碰到的像素都算作已批准，因此请求的修改边缘的抗锯齿不会被计入。上例中气球在矩形内变宽了 4 个单位，而矩形外一个 8 × 8 的小物件移动了：128 个像素，不到页面的 0.05 %，整页相似度分数会把它四舍五入掉。

保持情况与请求的修改分开报告：先是受保护的像素中有多少改变、它们所在的框（`damage`），再是已批准区域内改变的像素数量和位置，因此在区域内什么也没画出的编辑也能看出来。`--protect-tolerance N`（0 到 255，默认 0）允许像素的颜色或不透明度变化不超过 N 而不算改变；同一渲染器对未改变的像素绘制结果完全相同，所以默认是 0。共享样式、继承的定义以及重叠图形的绘制顺序的改动，即使上面的源代码比较没有点名任何部件（或只给出 `(document)`），在这里也会显现。

此检查只针对静止的 SVG。`width`、`height`、`viewBox` 或 `preserveAspectRatio` 不同、有动画或声音、有脚本，或渲染器拒绝的文件（外部引用、格式错误的标记）都记为 `protection-unverified`，绝不算通过；受保护的像素改变时记为 `protected-change`。两者的退出状态都是 1。JSON 中的 `protected` 包含 `status`（`preserved`、`changed` 或 `unverified`）、`unverified`（原因）、`preservation` 和 `requested_change`（各含 `pixels`、`changed_pixels`、`damage` 和 `damage_pixels`）、`tolerance`、`approved`、`page` 以及像素尺寸；无法比较时没有 `preservation`。通过 MCP 时，`check_svg` 在 `before_svg` 或 `before_path` 之外接受 `protect`、`approve`（`{x, y, width, height}` 的列表）和 `protect_tolerance`。在 Rust 中为 `document_svg::check::compare_protected`。

## 这些功能背后的研究 {#research}

| 研究 | 发现 | docsvg 的做法 |
|---|---|---|
| [Qwen-SVG](https://github.com/QwenLM/Qwen-SVG) 技术报告（2026） | 把画面、动作、文字和声音写成一个代码 SVG；CodeAudio 的结构和按部件命名的组 | 统计各角色、检查音频结构、带时间列出字幕、绘制静止画面 |
| [VGBench](https://arxiv.org/abs/2407.10972)（2024） | SVG 越长，模型理解越差；更高层的文本更易理解 | `prompt` 先发文字，保持 SVG 简短 |
| [StarVector](https://arxiv.org/abs/2312.11556)（2023） | 像素误差会误导：纯色背景上空白 SVG 也得高分 | `--reference` 加上结构和轮廓分数，单色图片时给出提示 |
| [RLRF](https://arxiv.org/abs/2505.20793)（2025） | 渲染 SVG，奖励像素和轮廓相似度，并惩罚过长代码，可训练出更好的图片转 SVG 模型 | 不用学习模型给出同样的分数和令牌数 |
| [SVGEditBench](https://arxiv.org/abs/2404.13710)（2024）、[UniSVG](https://arxiv.org/abs/2508.07766)（2025）、[OmniSVG](https://arxiv.org/abs/2504.06263)（2025） | 通过渲染并比较来给 SVG 答案打分（MSE、SSIM、学习相似度）；减少小数位和分隔符可减少令牌 | `--reference`；`prompt` 保留一位小数 |
| [Chat2SVG](https://arxiv.org/abs/2411.16602)（2024） | 让模型按 id 命名图形并报告改了哪些 id，其余部分就能保持不变；看着绘图修正，约两轮即可 | `--before` 和 `--allow`、`--mode outline`、带 `reference` 的 `render_svg` |
| [Keyframer](https://arxiv.org/abs/2402.06071)（2024） | 模型用 CSS 关键帧给命名图层加动画；需先去掉内联 transform，一次一个元素效果最好 | `animation-transform`、`animation-origin`、`animation-conflict` |
| [Vector Prism](https://arxiv.org/abs/2512.14336)（2025） | 动画前先按含义给部件分组，动作更连贯 | 大纲能看出部件是否命名、是否分组 |

学习型指标（DINO、LPIPS、CLIP）需要 docsvg 不附带的模型；这里的分数都不需要模型。

## 注意事项 {#pitfalls}

> [!WARNING]
> **只通过 `<img>` 展示模型生成的 SVG。** 模型写出的 SVG 不是你自己编写的。参见[原因](web.md#safety)。

> [!WARNING]
> **使用之前先检查回答。** 如[检查模型写出的内容](#check)所述，`docsvg check` 能找出损坏的标记、溢出或重叠的标签以及页面外的图形。文字宽度是估算的，也请查看 PNG。

> [!WARNING]
> **缩小，但保留 id。** `bpmn-shape-Validate_Order` 这样的 id 告诉模型每个元素是什么。`--remove-metadata` 会保留它们。

> [!WARNING]
> **长文档放不下。** 先用 `docsvg prompt --mode text --max-tokens N` 发送，只为需要的页面加上 SVG。

> [!WARNING]
> **令牌数是估算值。** `docsvg prompt` 用字符数除以三。实际的分词器会有差异，请在预算中留出余量。

> [!WARNING]
> **SVG 不能代替图片。** 关于页面外观的问题，请同时发送 PNG（`docsvg check page.svg --png page.png` 可以绘制）。

> [!WARNING]
> **会发声的 SVG 需要它的脚本。** 单独打开或在沙箱化的框架中打开，不要内联；任何 PNG、PDF 或 Office 副本都没有声音也不会动。见[代码即媒体](#code-media)。

> [!WARNING]
> **纯色图片上像素分数会误导。** 也要看 `structure` 和 `edges`，并查看 `diff.png`。见[与图片比较打分](#reference)。

## 相关页面 {#related}

- [Markdown、截图还是 SVG](llm-input.md): 把同一张幻灯片用三种方式交给模型的比较，以及何时用哪种。
- [图表](diagrams.md): BPMN、draw.io 和 Mermaid，即少样本示例的来源。
- [命令行](cli.md#ai): `prompt`、`check` 和 `mcp`，以及整理和缩小 SVG 的所有方法。
- [保存并查找转换结果](library.md): 代理工具使用的库。
- [AI 代理](https://ryusui-hiro.github.io/document-svg/ai.html): Claude Code 和 Codex 插件遵循的规则。
- [llms.txt](https://ryusui-hiro.github.io/document-svg/llms.txt): 面向语言模型的 document-svg 摘要。
