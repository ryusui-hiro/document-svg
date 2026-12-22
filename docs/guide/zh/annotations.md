# 锚点与标注

`docsvg manifest` 描述转换后的文档，让人和模型都能指向其中的部分；`docsvg annotate` 检查、定位、绘制这些标注，并把它们带到下一个版本，全程不使用任何模型。

适用于审阅者在图纸上做标记、模型提出标签再由人接受或拒绝，或者备注需要跟随文档从一个版本到下一个版本的场景。同一套约定在 Rust（`document_svg::sdk`）、Node.js、WebAssembly 和 MCP 服务器中都可以使用。

## 开始之前 {#before}

- `PATH` 中有比 2.3.0 更新的 `docsvg`。参见[安装](installation.md#cli)。
- 一份 docsvg 能转换的文档。只有[编号指向什么](#ids)中列出的格式才有源引用（单元格 ID、形状名称、工作表单元格），其他格式按页面上的位置定位。

## 描述文档 {#manifest}

```bash
docsvg manifest drawing.pdf --output anchors/drawing
```

```text
indexed 1 page(s), 6 element(s) of drawing.pdf into anchors/drawing (3 files)
```

```text
anchors/drawing/
  manifest.json              源文件、转换器、所有页面
  page-0001.svg              docsvg 绘制的页面
  page-0001.elements.json    页面的所有元素，按绘制顺序
```

`manifest.json` 记录：

- `sourceSha256` 和 `documentId`：转换的是哪些字节。要在多个版本之间使用同一个 ID，请传入 `--document-id`。
- `converter.version` 和 `converter.optionsDigest`，二者共同决定 `renditionId`：元素 ID 和边框只能在同一个 rendition 内比较。
- 每页的 `width`、`height`、`viewBox`，以及各[坐标系](#spaces)之间的矩阵。
- `sourceLocators`：该格式的读取器记录了哪些源引用，以及有多少元素带有源引用。

`page-NNNN.elements.json` 中的每个元素都有 `elementId`（SVG 的 `id`）、`parentId`、`paintOrder`、`role`、`sourceId`、以页面点为单位的 `bbox`（旋转的文字和图片还有 `quad`）、页面上的 `transform`、是否 `visible`、裁剪信息，文字元素还有 `text` 及其在页面文字中的 `textRange`。文字边框是估算值，标有 `approximate`。只有当源文件把某个文字元素作为前一个文字元素的延续来绘制时，该元素才带有 `continuesPreviousText: true`：它是同一个 PDF `TJ` 操作符中的下一个字符串，字号和方向相同，位于同一基线上，并且从前一个字符串的结尾处（字号的 0.15 之前到 0.05 之后）开始。仅仅相邻或在同一行的元素不会被标记。带删除线的文字有 `struck`：页面文本中的范围，`by` 为 `line-through`（源格式给文字加了删除线）或 `stroke`（像 PDF 那样另一条细线从文字中部穿过，按与 [`docsvg prompt`](llm-input.md) 相同的规则推测）。[有依据的回答](grounded-answers.md#checks) 不会把被划掉的数值当作当前值。

## 编写标注 {#write}

一个附属文件（sidecar）保存一份文档的所有标注。每条标注针对一页，用一个或多个选择器指向同一位置的不同写法：

```json
{
  "schemaVersion": "1.0",
  "documentId": "drawing",
  "revision": 1,
  "annotations": [
    {
      "schemaVersion": "1.0",
      "id": "valve-note",
      "target": {
        "documentId": "drawing",
        "pageId": "page-0001",
        "selectors": [
          { "type": "ElementSelector", "id": "pdf-text-1-6" },
          { "type": "TextQuoteSelector", "exact": "Valve V-101" }
        ]
      },
      "body": { "kind": "label", "label": "valve", "comment": "检查密封" },
      "origin": { "type": "manual", "author": "k.sato" },
      "review": { "status": "accepted" },
      "revision": 1
    }
  ]
}
```

| 选择器 | 指向 |
|---|---|
| `ElementSelector` `id` | 一个元素及其内容。 |
| `SourceSelector` `sourceId` | 读取器以该源 ID 记录的所有元素：draw.io 单元格、幻灯片形状、`Sheet1!B3`。 |
| `RectSelector`、`PolygonSelector`、`PolylineSelector`、`QuadSelector`、`PointSelector` | 区域、线或点，坐标系由 `space` 指定。 |
| `TextQuoteSelector` `exact`、`prefix`、`suffix` | 文字；前后文用来区分重复出现的文字。 |
| `TextPositionSelector` `start`、`end` | 页面文字中的一段范围，以码位计。 |
| `MultiRegionSelector` `selectors` | 合起来构成一个目标的多个区域。 |
| `TimeRangeSelector`、`LayerSelector` | 实验功能：参见[会动的 SVG](#media)。 |

`origin.type` 为 `manual`、`ai`、`imported` 或 `rule`。模型的提议要写明 `provider`、`model`、`runId` 和 `promptVersion`，`confidence` 按模型给出的值保留，状态从 `needs_review` 开始。JSON Schema 位于 [`schemas/1.0`](https://github.com/ryusui-hiro/document-svg/tree/main/schemas/1.0)。

### 一个词分成多个文字元素时 {#split-quote}

PDF 可能分段绘制一个词。`TextQuoteSelector.exact` 严格匹配 `page-NNNN.elements.json` 顶层的 `text`，而不是屏幕上的一行。索引按绘制顺序用换行符分隔文字元素。先在页面上核对位置，再根据首尾元素的 `textRange` 查看原文。偏移量从 0 开始，按 Unicode 码点计数，不含结束位置。

例如，前两个元素是 `Val` 和 `ve`，合起来占 `[0, 6)`。用以下 Python 3 命令查看 JSON 字符串：

```bash
python3 -c 'import json,sys; p=json.load(open(sys.argv[1],encoding="utf-8")); print(json.dumps(p["text"][int(sys.argv[2]):int(sys.argv[3])],ensure_ascii=False))' anchors/drawing/page-0001.elements.json 0 6
```

把输出的字符串连同转义的换行符一起放入 `exact`：

```json
{ "type": "TextQuoteSelector", "exact": "Val\nve" }
```

这次核对时，只在上面的旁注文件中保留这一个选择器，并使用索引中的值填写两处 `documentId` 和 `pageId`。`Valve` 和 `Val\nve` 都可能通过 `validate`，要用下面的 `resolve` 确认是否匹配。如果只有这两个元素，前者为 `orphaned`，后者为 `resolved`。不要删除换行符来拼接不同单元格或分栏。如果绘制顺序与引文不符，请改用已确认的元素 ID 或页面区域。

## 检查并定位标注 {#resolve}

```bash
docsvg annotate validate notes.json --manifest anchors/drawing/manifest.json
docsvg annotate resolve notes.json --manifest anchors/drawing/manifest.json
```

```text
valve-note Resolved on page-0001 at 158.0,284.0 16.2x65.4 pt [pdf-text-1-6]
```

`validate` 报告所有有问题的标注，而不只是第一条：不符合 schema、页面或元素 ID 不存在、文字范围越过末尾、区域在页面之外。`resolve` 给每条标注以下结果之一：

| 状态 | 含义 |
|---|---|
| `resolved` | 在一个位置找到：以页面点为单位的边框及其覆盖的元素。 |
| `orphaned` | 没有找到。 |
| `ambiguous` | 在多个位置找到（列出候选），或者各选择器指向不同位置。 |
| `stale` | 在另一个版本或 rendition 上创建：先[迁移](#reanchor)。 |
| `invalid`、`unsupported` | 格式错误，或本版本不读取的选择器。 |

`docsvg annotate hit-test --manifest … --page page-0001 --x 120 --y 80` 列出某点下方的元素，最上层的在前。有标注无法定位时退出码为 1，脚本可以据此停止。

## 坐标系 {#spaces}

| `space` | 单位与原点 |
|---|---|
| `page-pt`（默认） | 点，页面左上角为原点，y 向下。 |
| `normalized` | 相对页面宽高的 0..1。 |
| `svg-user` | 页面 SVG 的用户单位。 |
| `pixel` | 已绘制页面的像素；用 `viewport` 给出取点时的 CSS `width`、`height` 和 `devicePixelRatio`，缩放和高分屏都不会让位置偏移。 |
| `source` | 源文件自身的坐标：PDF 用户空间（应用 `/Rotate` 和 CropBox 之前）、输入 SVG 的 `viewBox` 单位、DXF 图纸单位。 |

清单中的 `sourceSpace` 按页描述这个坐标系。到页面点的换算全部在 `toPage` 矩阵里。在带 `/UserUnit` 的 PDF 页面上（用户空间的 1 个单位不是 1 pt），`visibleBox` 仍是文件中的原始坐标，`unit` 仍是 `"pt"`：它只是坐标系名义单位的标签，不是换算系数。一个 8.5 × 11 单位、`/UserUnit 72` 的页面，`visibleBox: [0, 0, 8.5, 11]`，`toPage: [72, 0, 0, -72, 0, 792]`，大小为 612 × 792 pt。以点为单位的长度请通过 `toPage` 换算，或使用页面的 `width` 和 `height`，不要只凭 `visibleBox` 和 `unit` 读取。

```json
{ "type": "PointSelector", "space": "pixel",
  "viewport": { "width": 1440, "height": 1080, "devicePixelRatio": 2 }, "x": 664, "y": 1264 }
```

在测试文档上，经任意坐标系往返后误差都在 0.5 pt 以内；这些测试文档包括带 CropBox 的旋转 PDF 页面、`viewBox` 不从 0,0 开始的 SVG，以及嵌套变换。

## 绘制与导出 {#overlay}

```bash
docsvg annotate overlay notes.json --manifest anchors/drawing/manifest.json \
  --page page-0001 --output overlay.svg --compose
docsvg annotate export notes.json --manifest anchors/drawing/manifest.json \
  --format w3c --output notes.w3c.json
```

叠加层是单独的 SVG：人工标注为蓝色，模型提议为琥珀色，尚未决定的用虚线。标签是转义后的文字。加上 `--compose` 时，页面原样嵌入在下方，删除 `docsvg-annotations` 组即可还原页面原本的样子。

导出格式有 `jsonl`、`w3c`（Web Annotation）、`coco` 和 `yolo`（一个文件夹）。每种格式都会说明它无法保存的内容：COCO 和 YOLO 只保留边框和标签；W3C 没有元素 ID 或源 ID 的选择器，这些会以 `docsvg:` 扩展写出。

## 把标注迁移到新版本 {#reanchor}

```bash
docsvg manifest drawing-v2.pdf --output anchors/v2 --document-id drawing
docsvg annotate reanchor notes.json --from anchors/drawing/manifest.json \
  --to anchors/v2/manifest.json --output notes-v2.json
```

```text
valve-note Resolved by text
pump-note Orphaned by none
  what lies in the annotated region changed, so its geometry is not carried over
total-note Ambiguous by text
  text matches 2 places
  candidate on page-0001: pdf-text-1-7
  candidate on page-0001: pdf-text-1-8
```

每条标注按最可靠的线索依次查找：指向单个对象的源 ID、来自源文件且文字或大小相同的元素 ID、文字，最后是区域内容完全没有变化时的位置。找到的标注会按新版本改写，并记录 `reanchored`；`orphaned` 和 `ambiguous` 的标注保持原样，留给人来重新放置。 文稿[修订](approval-decks.md#revise-annotations)之后，加上 `--revised DIR` 会略去该次修订已应用的标注。

`docsvg annotate merge notes.json --candidates run-2.json --output merged.json` 加入模型重新运行的结果，但不会覆盖人创建或已经决定的内容：不同的提议会带上 `conflictsWith` 并列添加。

## 编号指向什么 {#ids}

| 格式 | 源引用 |
|---|---|
| PDF | 页面，以及绘制所用的字体、图像或渐变。它们指向资源而不是具体的标记，所以不用于迁移。 |
| PowerPoint | 形状名称和表格单元格。 |
| Excel | 单元格（`Sheet1!B3`）、区域和对象名称。 |
| Word | 仅表格单元格。 |
| draw.io、Visio | 单元格和形状 ID。 |
| DXF | 图层。 |
| SVG 输入 | 无：按位置定位。 |

## 在代码和代理中使用 {#api}

```js
const { indexDocument, resolveAnnotations, hitTest } = require('document-svg')
const document = await indexDocument('drawing.pdf', { documentId: 'drawing' })
const resolutions = resolveAnnotations(notes, document)
const { hits } = hitTest(document, 'page-0001', 0.5, 0.5, { space: 'normalized' })
```

- **Rust：** `document_svg::sdk::index_path`、`resolve_all`、`hit_test`、`reanchor_all`、`render_overlay`、`export`。
- **Node.js：** `indexDocument`、`validateAnnotations`、`resolveAnnotations`、`hitTest`、`mapPoint`、`renderAnnotationOverlay`、`reanchorAnnotations`、`exportAnnotations`、`mergeAnnotationCandidates`。
- **WebAssembly：** 同样的函数，使用蛇形命名（`index_document` 读取 PDF 和 Office 字节）。
- **MCP：** `index_document`、`validate_annotations`、`resolve_annotations`、`hit_test`、`draw_annotations` 和 `reanchor_annotations`，只在服务器的 `--root` 文件夹内工作。

## 会动的 SVG {#media}

```bash
docsvg annotate media scene.svg --start 1 --end 3 --id kite
```

实验功能。对于以代码形式包含动画和声音的 SVG（Qwen-SVG 风格），`TimeRangeSelector` 和 `LayerSelector` 可以指向秒数，以及图像、语言、动画、声音各层。结果列出该时间段显示的字幕、指定元素在开始和结束时的位置，以及静态预览会丢失的内容。两个时刻之间的运动不做采样，也不运行任何脚本。模型对所看到的帧给出的带时间的发现，可以通过 `docsvg motion findings` 作为 `TimeRangeSelector` 标注接收：参见[把 SVG 动效作为视频给模型看](video-read.md#findings)。

## 测量 {#bench}

```bash
python3 scripts/benchmark-annotations.py
```

在 `tests/fixtures/sdk` 上运行 `docsvg annotate bench`，报告显式 ID 的解析准确率、坐标误差、迁移结果，以及限定范围的修改中意外改动的比例。不使用网络，也不使用模型。

## 注意事项 {#pitfalls}

> [!WARNING]
> **ID 属于某一个 rendition。** docsvg 版本或选项改变后 `renditionId` 也会改变；在旧 rendition 上创建的标注即使源文件没变，在迁移之前也会是 `stale`。

> [!WARNING]
> **以 `@` 开头的 ID 表示位置。** 没有 SVG ID 的元素会得到 `@0.2.1` 这样表示树中位置的编号，编辑后就会失效；请改用文字或区域来指向。

> [!WARNING]
> **文字边框是估算值。** 它们由字号而不是字形轮廓得出，并标有 `approximate`。请留出一两个点的余量。

> [!WARNING]
> **`ambiguous` 的意思是去问人。** SDK 不会在几个同样可能的位置中替你挑一个，调用它的代码也不应该这样做。

## 相关页面 {#related}

- [命令行](cli.md)：`docsvg` 的所有子命令。
- [面向 AI 提示词的 SVG](ai.md)：`check` 以及模型可以修改的编辑范围。
- [Node.js](node.md)：包含这些函数的 Node.js 包。
- [保存并查找转换结果](library.md)：代理工具使用的资料库。
- [标注会话](sessions.md)：应用或 MCP 宿主在查看器周围保存的选区、决定和未保存的更改。
- [检查配方](inspection-recipes.md)：在同一类文档上重复演示过的检查。
- [有据回答的核验](grounded-answers.md)：按所引的页、原文和元素逐条核验模型的回答。
- [多个模型标注的比对](model-comparison.md)：按位置对齐多个模型的标注，只把分歧交给人看。
- [把会议录像中的意见变成标注](meeting-remarks.md)：把模型从录像中提取的意见变成标注，页面由帧决定，位置由引文决定。
