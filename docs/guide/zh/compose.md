# 用可视化规格生成图

`docsvg compose` 把用 JSON 写成的一页说明图一次绘制为 SVG、PNG、PDF 和 PowerPoint，并报告每个文件中哪些部分仍可编辑。

可视化规格面向应用或语言模型编写的图：架构概览、流程、信息图。它把图要表达的内容和元素的位置分开保存，所以标签、主题或新增的方框只需在规格里改一次，所有文件都会重新绘制。元素之间的关系和生成图所用的数据以旁注文件（sidecar）的形式写在图的旁边，不需要从路径数据中反推含义。

## 开始之前 {#before}

- 比 2.3.0 更新的 docsvg，或本仓库的检出副本。参见[安装](installation.md)。
- 一个规格文件。`docsvg compose --schema` 会输出 JSON Schema，它与仓库中的 [`schemas/visual-spec-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/visual-spec-1.0.schema.json) 相同。
- 图中显示的图片，放在规格旁边的文件或 `data:` URI。不会从网络获取任何内容。

## 绘制规格 {#compose}

<!-- tabs -->
### 命令行

```bash
docsvg compose diagram.json --output out
docsvg compose diagram.json --output out --format svg,pptx --name overview
```

### Rust

```rust
use document_svg::visual_spec::{compose_files, ComposeOptions, ExportOptions};

let report = compose_files(
    "diagram.json".as_ref(),
    "out".as_ref(),
    &[],
    &ComposeOptions::default(),
    &ExportOptions::default(),
)?;
for output in &report.outputs {
    println!("{:?}: {} text boxes editable", output.format, output.editable.text);
}
```
<!-- /tabs -->

输出文件夹中会有：

| 文件 | 内容 |
|---|---|
| `diagram.svg` | 图本身。每个元素是一个 `<g>`，其 `id` 就是元素的 id |
| `diagram.png`、`diagram.pdf`、`diagram.pptx` | 由该 SVG 绘制的其他格式 |
| `diagram.sidecar.json` | 每个元素的 id、框、文字和数据，关系，每条连接线的两端和路径，素材，以及输入数据 |
| `diagram.spec.json` | 实际绘制的规格（应用 `--change` 之后） |
| `diagram.report.json` | 每种格式保留了什么，文字和图片出了什么问题，以及每一步用了多长时间 |

同名文件会被替换，所以再次运行命令就会重新生成全部文件。

## 规格包含什么 {#spec}

```json
{
  "version": "1.0",
  "units": "px",
  "canvas": {"width": 640, "height": 240},
  "theme": {"preset": "light"},
  "assets": {"logo": {"src": "assets/logo.png"}},
  "elements": [
    {"id": "web", "type": "shape", "text": "Web アプリ"},
    {"id": "db", "type": "shape", "shape": "rounded_rect", "text": "Database", "data": {"engine": "postgresql"}},
    {"id": "logo", "type": "image", "asset": "logo", "alt": "Company logo"},
    {"id": "c1", "type": "connector", "relation": "r1", "text": "SQL"}
  ],
  "relations": [{"id": "r1", "from": "web", "to": "db", "kind": "reads-writes"}],
  "placement": {
    "web": {"x": 40, "y": 80, "width": 160, "height": 70},
    "db": {"x": 420, "y": 80, "width": 160, "height": 70},
    "logo": {"x": 580, "y": 16, "width": 40, "height": 40}
  },
  "data": {"source": "inventory.csv"}
}
```

| 部分 | 内容 |
|---|---|
| `canvas` | 页面大小（即所有格式的输出大小）和背景 |
| `units` | 所有长度的单位：`px`（默认）、`pt`、`mm` 或 `in` |
| `theme` | 预设（`light`、`dark`、`print`）、字体、尺寸和按名称定义的颜色 |
| `elements` | 按绘制顺序排列的内容：`text`、`shape`（`rect`、`rounded_rect`、`ellipse`、`diamond`、`path`）、`image`、带 `children` 的 `group`，以及 `connector` |
| `relations` | 一条连接的含义，用它连接的 id 表示；由连接线绘制 |
| `assets` | 按 id 列出的图片：相对于规格的路径，或 `data:` URI |
| `placement` | 按 id 给出每个元素的位置 |
| `data`、`extensions` | 你的输入数据和给其他工具的设置，原样保留 |

id 可以使用任何文字的字母、数字、`_` 和 `-`，元素和关系共用一套 id。颜色为 `#RRGGBB`、`#RGB`、`none`，或主题颜色名：`background`、`surface`、`group`、`primary`、`on_primary`、`accent`、`text`、`muted`、`border`、`connector`。

## 位置与布局 {#placement}

`x` 和 `y` 相对于画布，或相对于元素所在的组。大小来自 `width` 和 `height`，没有时由内容决定：形状随标签变大，图片保持自身比例，组包住其子元素。

位置中带有 `layout` 的组会自行排列没有 `x` 和 `y` 的子元素：

```json
"placement": {
  "private": {"x": 300, "y": 60, "layout": {"direction": "column", "gap": 24, "padding": 16}}
}
```

`direction` 为 `row`、`column` 或 `grid`（配合 `columns`）。连接线不需要位置：它在所连接元素相对的两边之间（或指定的 `side`）以 `straight` 或 `elbow`（只有水平和垂直线段）连接，箭头位于 `end`（默认）、`start`、`both` 或 `none`。

文字在空格处换行，中文和日文在字符之间换行，只有单个单词本身超宽时才在单词内部换行。仍然放不下的文字会最多缩小 40 %（`overflow: shrink`，默认）、在框处截断（`clip`）或任其溢出（`visible`），每种情况都会报告。

## 检查规格 {#validate}

```bash
docsvg compose diagram.json --check
```

每条结果都有代码、指向位置的 JSON Pointer、元素、原因和处理办法。有错误时不绘制；警告不影响绘制。

| 代码 | 含义 |
|---|---|
| `schema` | JSON 无法解析或不符合模式；位置是行号和列号 |
| `undefined-id`、`undefined-asset` | 连接线、关系、位置或图片引用了不存在的东西 |
| `unresolved-asset` | 无法读取图片：文件不存在、位于规格文件夹之外、是 URL，或不是 PNG、JPEG、GIF、WebP、SVG |
| `invalid-coordinate`、`missing-placement` | 大小不大于 0、只给了 `x` 和 `y` 之一、数值过大，或根本没有位置 |
| `duplicate-id`、`invalid-id`、`invalid-color`、`invalid-style` | 如名称所示 |
| `text-shrunk`、`text-overflow`、`text-clipped`、`outside-canvas` | 不使用字体估算出的布局警告 |

`--allow-missing-assets` 把 `unresolved-asset` 变为警告，并用带标记的占位框代替图片。

## 改一次，全部重新生成 {#changes}

变更文件是一个 JSON 数组，其中的编辑按顺序应用到规格上，要么全部应用，要么都不应用：

```json
[
  {"op": "set_text", "id": "web", "text": "Order API"},
  {"op": "set_theme", "theme": {"preset": "dark"}},
  {"op": "add_element", "parent": "private", "element": {"id": "cache", "type": "shape", "text": "Cache"}},
  {"op": "add_element", "element": {"id": "c2", "type": "connector", "from": "web", "to": "cache"}}
]
```

```bash
docsvg compose diagram.json --output out --change edits.json
```

其他编辑有 `set_style`、`remove_element`、`set_placement`、`set_data`、`set_relation` 和 `set_asset`。`out/diagram.spec.json` 是修改后的规格，可直接作为下一次的输入。

## 各格式保留什么 {#formats}

| 格式 | 类型 | 仍可编辑的部分 | 变成图片的部分 |
|---|---|---|---|
| SVG | 矢量 | `<text>` 文字，路径形式的形状和连接线，每个元素都是带 id 的组 | 素材图片，原样嵌入 |
| PNG | 栅格，96 dpi | 无 | 整页 |
| PDF | 栅格，96 dpi | 无；文字不可选择 | 整页：当前的 PDF 导出把绘制好的页面作为图片嵌入 |
| PPTX | 矢量 | 形状、文本框、图片、组和直线连接线，以规格中的 id 命名 | 可编辑重建无法表示的部分，按原因计数 |

在 PowerPoint 中，连接线没有粘附到它所连接的形状上，箭头是单独的三角形，标签是与形状编为一组的文本框而不是形状自身的文字，圆角矩形、椭圆和菱形是自由形状。关系和数据只在旁注文件中。没有任何格式是其他应用的源文件：不存在可恢复的电子表格公式或 CAD 约束。

## 报告与旁注文件 {#report}

`diagram.report.json` 对每种格式给出 `fidelity`、`editable` 计数（`text`、`shapes`、`connectors`、`images`、`groups`、`pictures`）、`kept_as_pictures`、`connectors`、`unsupported` 和导出器自己的 `warnings`，以及文件大小和耗时。在这些之上还有：

- `text.missing_glyphs`：任何已安装字体都画不出的字符，按元素列出并附码位。
- `text.overflow`：用已安装字体绘制时超出其框的行（`overflow`）或在框处被截断的行（`clipped`），两个框都以点为单位。
- `unresolved_assets` 和 `placeholders`：无法加载的图片，以及用占位框代替的图片元素。
- `timings`（检查、布局、SVG）和 `export_ms`，与每个输出自己的耗时分开。

旁注文件按深度优先列出每个元素，包含 `parent`、以规格单位表示的 `frame`、`text` 及其换行后的 `lines`、`data`，连接线还有 `from`、`to`、`relation` 和 `points`。在同一台机器上，相同的规格和设置会得到逐字节相同的 SVG、旁注文件、PNG、PDF 和 PPTX。

## 在浏览器中使用 {#browser}

WebAssembly 包可以检查、布局规格并绘制出 SVG 和旁注文件，不使用文件，也不访问网络：

```javascript
import initializeWasm, { compose_visual_spec } from './pkg/document_svg_wasm.js'
await initializeWasm()
const result = compose_visual_spec(JSON.stringify(spec), { changes: JSON.stringify(edits) })
if (result.ok) preview.src = URL.createObjectURL(new Blob([result.svg], { type: 'image/svg+xml' }))
else console.table(result.diagnostics)
```

在浏览器中图片必须是 `data:` URI。`result.capabilities` 把 PNG、PDF 和 PPTX 列为 `available: false`、`runs: "native"`：它们由本机导出器生成，该导出器读写文件并使用系统字体绘制文字。

## 模型与代理 {#models}

docsvg 从不调用模型。应用把自己的模型放在 `SpecProvider` trait 之后，然后调用 `generate`，它会检查每次的回答，并把检查结果送回去再试一次；`FakeProvider` 按列表依次作答，因此测试和 CI 可以离线运行，不需要密钥，也不需要下载。

```rust
use document_svg::visual_spec::{generate, FakeProvider, GenerateOptions, InlineAssetsOnly};

let mut provider = FakeProvider::new([answer_json]);
let generated = generate(&mut provider, "Draw the order system", &InlineAssetsOnly, &GenerateOptions::default())?;
```

通过 MCP，`compose_visual` 接受 `spec` 或 `path`、`output`、`formats`、`changes`、`allow_missing_assets` 和 `check_only`，返回检查结果或报告。它只在服务器允许使用的文件夹中写入。

对于数字必须来自数据的幻灯片（例如审批幻灯片），`docsvg compose deck` 按页运行同样的循环并增加检查（正文中直接写出的数字、重叠、留白、对齐、用已安装字体画出的文字），并把画出的页面以 PNG 发回。见[审批幻灯片](approval-decks.md)。

## 注意事项 {#pitfalls}

> [!WARNING]
> 布局用固定的字符宽度而不是字体来测量文字，所以在任何地方结果都相同。真实字体可能更宽：在相信一个很紧的框之前，先看报告中的 `text.overflow` 或 PNG。

> [!WARNING]
> PDF 是 96 dpi 的页面图片。需要打印或可选择的文字时，请使用 SVG 或 PPTX。

> [!WARNING]
> PowerPoint 中的连接线没有粘附到形状上。在 PowerPoint 中移动方框时连接线会留在原处；请改为修改规格并重新生成。

> [!WARNING]
> 缺少图片时，除非给出 `--allow-missing-assets`，规格会被拒绝；给出时会画出红色的占位框。发布前请查看 `unresolved_assets`。

## 相关页面 {#related}

- [命令行](cli.md)：其他所有 `docsvg` 命令。
- [用于 AI 提示词的 SVG](ai.md)：检查模型写出的 SVG，以及 MCP 服务器。
- [在网页中显示页面](web.md)：WebAssembly 包。
- [阅读转换报告](reports.md)：其他输出旁边的报告。
