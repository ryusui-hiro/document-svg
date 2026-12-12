# 用数据生成制作物的模板

`docsvg template render` 把 CSV 或 JSON 文件中的每一行填入同一个设计，并按这个设计拥有的每一种尺寸绘制：A4 传单、网页横幅、社交媒体方形卡片、16:9 幻灯片。它为每条记录和每种尺寸写出文件，并写出一份清单，记录输入了什么，以及每个输出缺了什么、截掉了什么、哪些画不出来。

模板是一份带 `{{field}}` 绑定的[可视化规格](compose.md)，再加上记录所含字段的类型、决定显示内容的声明式规则，以及各渠道的尺寸。价格、型号和日期始终来自数据，并按模板给出的规则书写（小数位、货币、日期格式、区域设置）；模板中没有会被执行的代码。某条记录变化时，只重新绘制这条记录的输出。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或仓库的检出副本。参见[安装](installation.md)。
- 模板文件。`docsvg template schema` 会打印 JSON Schema，也就是仓库中的 [`schemas/template-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/template-1.0.schema.json)。其中的 `spec` 见[可视化规格指南](compose.md)。
- 数据：带标题行的 `.csv` 文件，或记录组成的 `.json` 数组。数据中引用的图片是数据旁边的文件或 `data:` URI；不会从网络获取任何内容。

## 渲染模板 {#render}

<!-- tabs -->
### 命令行

```bash
docsvg template render card.json --data products.csv --output out
docsvg template render card.json --data products.csv --output out --channel square,banner --record A-100
docsvg template render card.json --data products.csv --output out --changed
```

### Rust

```rust
use document_svg::templates::{render_files, NoCopy, RenderOptions};

let manifest = render_files(
    "card.json".as_ref(),
    "products.csv".as_ref(),
    "out".as_ref(),
    &RenderOptions::default(),
    &NoCopy,
)?;
for output in &manifest.outputs {
    println!("{} {}: {:?}, missing {:?}", output.record_id, output.channel, output.status, output.missing_fields);
}
```
<!-- /tabs -->

输出文件夹中，每条记录有一个以其 ID 命名的文件夹：

| 文件 | 内容 |
|---|---|
| `A-100/square.svg`、`.png`、`.pdf`、`.pptx` | 按渠道 `square` 绘制的记录，格式由渠道指定 |
| `A-100/square.sidecar.json` | 每个元素的 ID、框和文字，以及记录的值和每个值的来源 |
| `A-100/square.spec.json` | 模板为这条记录和这个渠道生成的可视化规格 |
| `A-100/square.report.json` | 它的[作图报告](compose.md#report)，不含耗时 |
| `manifest.json` | 输入的哈希、模板版本、字体、区域设置、每种格式保留的内容，以及每条记录每个渠道的条目 |

## 模板包含什么 {#template}

```json
{
  "template_version": "1.0",
  "id": "product-card",
  "revision": "2026.12-1",
  "locale": "ja-JP",
  "record_id": "sku",
  "fields": {
    "sku": {"required": true},
    "name": {"required": true, "max_chars": 40},
    "price": {"type": "money", "required": true, "currency_field": "currency"},
    "currency": {"default": "JPY"},
    "release": {"type": "date", "format": "YYYY年M月D日"},
    "image": {"type": "image"},
    "features": {"type": "list"}
  },
  "spec": {
    "version": "1.0",
    "assets": {"photo": {"src": "{{image}}"}},
    "elements": [
      {"id": "photo", "type": "image", "asset": "photo", "alt": "{{name}}"},
      {"id": "name", "type": "text", "text": "{{name}}"},
      {"id": "price", "type": "text", "text": "{{price}}"},
      {"id": "features", "type": "group", "children": [
        {"id": "feature", "type": "text", "text": "• {{item}}"}
      ]}
    ]
  },
  "rules": {"feature": {"repeat": {"field": "features", "max": 3}}},
  "channels": {
    "a4": {"units": "mm", "canvas": {"width": 210, "height": 297}, "placement": {"...": {}}},
    "banner": {"canvas": {"width": 1200, "height": 400}, "hide": ["features"], "rules": {"name": {"max_chars": 28}}},
    "square": {"canvas": {"width": 1080, "height": 1080}, "placement": {"...": {}}}
  }
}
```

| 部分 | 包含 |
|---|---|
| `fields` | 每个字段的 `type` 和书写方式；缺少 `required` 字段的记录不绘制 |
| `spec` | 一份可视化规格，其元素的 `text` 和 `alt`、素材的 `src` 以及 `meta` 标题中可以写 `{{field}}` |
| `rules` | 按元素 ID：`visible_when`、`repeat` 和 `max_chars` |
| `channels` | 按渠道 ID：`canvas`、`units`、`theme`、`placement`、`styles`、`rules`、`hide` 和 `formats`（默认 `svg`、`png`、`pdf`） |
| `brand` | 每个渠道的起点主题，`status` 为 `confirmed`（已确认）或 `candidate`（候选） |
| `fonts` | 设计需要的字体；未安装的会被报告 |
| `example` | 没有数据时用来检查模板的记录 |

记录 ID 是输出文件夹的名称，因此只能包含字母、数字、`_`、`-` 和 `.`。两条记录 ID 相同时（文件系统可能不区分大小写，所以只差大小写也算相同），两条都不绘制，而不是一条覆盖另一条。

## 字段类型和格式 {#fields}

| 类型 | 读取 | 书写为 |
|---|---|---|
| `text` | 任意文字；除非设了 `single_line`，否则保留换行 | 原样。超过 `max_chars` 会报告 |
| `number` | `12.5`、`-3`、`1e3`；不接受 `1,980` | `decimals`、`grouping`、`prefix`、`suffix`，按区域设置 |
| `money` | 金额，以及 `currency` 或 `currency_field` | 货币的辅币位数（`JPY` 为 0，`USD` 为 2）、符号或 `display: code`，按区域设置；也可用 `{amount}円` 这样的 `pattern` |
| `date` | `YYYY-MM-DD`，按日历检查 | 使用 `YYYY`、`MM`、`M`、`DD`、`D`、`MMM`、`MMMM` 的 `format`，`[...]` 中的文字原样保留 |
| `boolean` | `true`/`false`、`yes`/`no`、`1`/`0` | 真和假各自的 `labels` |
| `image` | 相对于数据文件的路径，或 `data:` URI | 素材显示的图片 |
| `list` | JSON 数组，或按 `separator`（默认为竖线）分隔的文字 | 用 `join` 连接的文字，或用 `repeat` 每项一个元素 |

舍入按十进制进行，远离零方向舍入，所以 `2.675` 变成 `2.68`，而不是二进制浮点数给出的结果。英语、日语、中文和韩语写作 `1,234.50`；德语、西班牙语、意大利语、荷兰语和葡萄牙语写作 `1.234,50 €`；法语和北欧语言用空格分隔千位。表中没有的区域设置按英语方式书写，并会报告。

无法按类型读取的值（价格写成 `1,980`、日期写成 `2026-02-30`）会像缺少必填字段一样使该记录停止。文字中的控制字符会被删除并报告。

## 规则：显示、重复和字数 {#rules}

```json
"rules": {
  "sale": {"visible_when": {"field": "on_sale", "equals": true}},
  "name_en": {"visible_when": {"field": "name_en", "present": true}},
  "feature": {"repeat": {"field": "features", "max": 3}},
  "name": {"max_chars": 40}
}
```

条件是一个 `field` 加上 `present`、`equals`、`not_equals`、`in`、`greater_than`、`less_than` 之一，或者用 `all`、`any`、`not` 包住其他条件。重复的元素按列表的每一项复制为 `feature-1`、`feature-2`……，由带 `layout` 的组决定它们的位置；`{{item}}`、`{{item.KEY}}` 和 `{{index}}` 指向该项。超过 `max` 的项不绘制，并列出。`max_chars` 把文字截到该字数并以 `…` 结尾，并列出；不设时，放不下的文字按可视化规格的 `overflow` 缩小、裁切或溢出，并被报告。

两端被隐藏的连接线和关系也不绘制，并列出。

## 清单 {#manifest}

`manifest.json` 记录输入：模板的路径、`revision` 和 SHA-256，数据的路径、类型、SHA-256 和列，区域设置，品牌设置的状态，需要的字体和缺少的字体，每个渠道的尺寸和格式，以及一张能力表，把可编辑的格式（`keeps: "editable"`：SVG 和 PPTX）与只保留外观的格式（`keeps: "appearance"`：PNG 和 PDF，每页一张图片）分开。

`outputs` 中的每个条目是一条记录在一个渠道上的结果：

| 字段 | 说明 |
|---|---|
| `status` | `written`（已绘制）、`unchanged`（使用 `--changed` 时未变化）、`skipped`（本次未要求，带 `up_to_date`）或 `failed`（未能绘制） |
| `input_sha256`、`key` | 读取的记录的哈希，以及决定输出的全部内容的哈希 |
| `files` | 每个文件的路径、大小和 SHA-256 |
| `missing_fields`、`defaulted_fields`、`generated_fields` | 以空值绘制的字段、用默认值填入的字段、用文案候选填入的字段 |
| `dropped` | 未绘制的元素及其 `kind`：渠道 `hidden`、`condition`、`empty-list`、`beyond-max`、`joins-dropped` |
| `truncated`、`shrunk`、`overflow` | 被 `max_chars` 截断、被缩小、或用已安装字体绘制时超出框的文字 |
| `missing_glyphs` | 没有任何已安装字体能绘制的字符 |
| `unresolved_assets`、`assets` | 无法读取的图片（画出带标记的占位框），以及每张图片的来源字段和 SHA-256 |
| `formats` | 每种格式的 `keeps`、可编辑部件的数量，以及变成图片的部分 |

`stale` 列出上一次清单中、其记录或渠道已不存在的条目；它们的文件保留原处。使用 `--strict` 时，只要有任何输出存在缺失字段、被截断的文字、被丢弃的列表项、溢出的文字、缺失的字形或无法读取的图片，命令就会失败。

## 改一条记录，只重绘一条 {#changes}

使用 `--changed` 时，如果某个输出的填充后规格、图片、格式和 docsvg 版本与清单记录的相同，且文件未变，就不会重新绘制。修改一行后运行同一命令：只写出这条记录的输出，其他为 `unchanged`，行的顺序无关紧要。图片变化时，使用它的记录会重绘。`--record` 和 `--channel` 只绘制指定的部分，其他条目以 `skipped` 保留。

相同的模板、数据、设置和已安装字体会给出逐字节相同的文件，包括清单。

## 生成文案和模型 {#copy}

docsvg 从不调用模型。标有 `"source": "generated"` 的 `text` 字段在数据中没有值时使用文案候选。候选来自应用把模型接在其后的 `CopyProvider`，或来自如下文件：

```json
{"provider": "copywriter v3", "records": {"A-100": {"tagline": "朝の一杯に、すっきりした香り。"}}}
```

```bash
docsvg template render card.json --data products.csv --output out --copy copy.json
```

只有文字可以生成：把价格、数字或日期标为 `generated` 的模板会被拒绝。数据自身的值始终优先于候选，旁注文件和清单会说明哪些字段由哪个提供方生成。测试使用像上面这样的固定文件，因此不需要网络，也不需要密钥。

## 从图中裁出的图片 {#extract}

标志或徽章往往只作为品牌规范图这类大 SVG 的一部分存在。`docsvg template extract` 把它裁成模板可以显示的图片：

```bash
docsvg template extract brand-sheet.svg --id badge --output assets/badge.svg
```

新的 SVG 保留元素所在的组（及其 `transform`、`clip-path`、`opacity` 和继承的样式）、图中的 `<style>` 块，以及元素引用的每个渐变、剪切路径、遮罩、图案、滤镜、标记、符号和图片，还有它们再引用的内容（从另一个渐变继承色标的渐变会把两者都带上）。它的 `viewBox` 是元素绘制的区域，所以单独显示时与在图中一样。报告列出保留的定义、变换、对文件或 URL 的引用（保留为引用，不会获取）以及不存在的 ID。位于 `<defs>` 或嵌套 `<svg>` 中的元素会被拒绝。

## 只检查不绘制 {#check}

```bash
docsvg template check card.json
docsvg template check card.json --data products.csv
```

检查内容包括：绑定到不存在的字段、规则用在类型不符的字段上、渠道中写了未知的元素 ID，以及每个渠道用 `example` 记录生成的可视化规格。加上 `--data` 时，会像渲染时一样读取所有记录并填入每个渠道，但不写文件。通过 MCP，`render_template` 工具接受同样的 `template`、`data`、`output`、`channels`、`records`、`formats`、`changed`、`copy` 和 `check_only`。

## 注意事项 {#pitfalls}

> [!WARNING]
> 布局用固定的字符宽度而不是字体来测量文字。较长的商品名可能在估算中放得下，绘制时却超出框。印刷前请查看清单中的 `overflow` 或 PNG。

> [!WARNING]
> PNG 和 PDF 是 96 dpi 的页面图片，没有色彩管理、出血或印前检查，不能直接交付印刷。需要有人修改结果时，请使用 SVG 或 PPTX。

> [!WARNING]
> 缺少图片不会使记录停止：会画出带标记的占位框，并在输出的 `unresolved_assets` 中列出。在 CI 中请使用 `--strict`，让这样的输出使运行失败。

> [!WARNING]
> 数据中的数字不要带千位分隔符，小数点用 `.`。`1,980` 会被拒绝，而不是被读作一千九百八十或 1.98。

## 相关页面 {#related}

- [用可视化规格生成图](compose.md)：模板中的 `spec` 和作图报告。
- [命令行](cli.md)：其他所有 `docsvg` 命令。
- [用于 AI 提示词的 SVG](ai.md)：MCP 服务器及其工具。
- [阅读转换报告](reports.md)：其他输出旁边的报告。
