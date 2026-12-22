# 审批幻灯片

`docsvg compose deck` 让模型只负责审批（稟議）幻灯片的布局：模型把每一页写成 [visual spec](compose.md)，docsvg 测量它，把需要修改的地方连同页面的图片一起发回，所有页面通过后写出一个可编辑的 PowerPoint、一个 PDF，以及每页的 SVG 和 PNG（issue [#438](https://github.com/ryusui-hiro/document-svg/issues/438)）。

模型从不输入数字。页面上的金额、日期和数量都是 `{{field}}` 绑定，和[模板](templates.md)一样从数据填入；正文里自己写了数字的会被发回。模型擅长的事（什么放在哪里）交给模型，它容易出错的事（数字、放不下的文字、叠在一起的框）由 docsvg 测量。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或仓库的检出。见[安装](installation.md)。
- 一个 deck 文件（`schemas/deck-1.0.schema.json`，由 `docsvg compose deck --schema` 输出）：页面的顺序、数据字段和公司的外观。
- 数据：字段值组成的 JSON 对象，或只有一行的 CSV 文件。
- 模型的回答。docsvg 不调用模型：应用把自己的模型放在 `SpecProvider` trait 后面，或者自己调用模型，再用 `--page` 和 `--check` 逐个检查回答。`--answers` 回放事先记下的回答，测试就是这样运行的。
- 主题指定的字体，安装在运行检查的机器上。日文或中文正文需要相应的字体，否则每个字符都会被当作没有字体能画的字符发回。
- 仓库中虚构的示例 `tests/fixtures/deck/`：冲压线更新，包括三个方案、费用对比表、效果和审批事项；假模型在两页上第一次回答是错的。

## 制作幻灯片 {#quick}

<!-- tabs -->
### 命令行

```bash
# 每一页都通过检查后再写出整套幻灯片
docsvg compose deck press-line-renewal.deck.json --data press-line-renewal.data.json \
  --answers press-line-renewal.answers.json --output out

# 自己调用模型的应用：一次一页
docsvg compose deck deck.json --data data.json --page cost > request.json
docsvg compose deck deck.json --data data.json --page cost --check answer.json --png cost.png
```

### Rust

```rust
use document_svg::deck::{compose_deck_files, DeckOptions};
use document_svg::visual_spec::{ProviderRequest, SpecProvider};

struct MyModel;
impl SpecProvider for MyModel {
    fn propose(&mut self, request: &ProviderRequest) -> Result<String, String> {
        // request.context：页面、画布、主题、带值的字段、规则、起始页
        // request.diagnostics：要修改的地方，各带 hint；request.rendered_png：画出的页面
        call_your_model(request)
    }
}

let report = compose_deck_files("deck.json".as_ref(), "data.json".as_ref(),
                                &mut MyModel, "out".as_ref(), &DeckOptions::default())?;
assert!(report.complete);
```
<!-- /tabs -->

示例按页输出尝试了几次（方案页和费用页各两次）、写出的文件，以及在 PowerPoint 中仍可编辑的内容：

```text
  page 2 options          passed after 2 attempt(s)
  page 3 cost             passed after 2 attempt(s)
  deck.pptx PPTX (15908 bytes, 5 page(s), vector)
  editable in PowerPoint: 63 text boxes, 39 shapes, 1 connectors, 0 tables (0 cells), 0 images
```

## deck 文件 {#deck}

```json
{
  "deck_version": "1.0",
  "id": "press-line-renewal",
  "title": "Press line renewal: request for approval",
  "locale": "en-US",
  "canvas": {"width": 960, "height": 540},
  "theme": {"preset": "light", "colors": {"primary": "#1f4e79", "accent": "#c55a11"}},
  "margin": 32,
  "fields": {
    "b_initial": {"type": "money", "currency": "JPY", "required": true},
    "decision_date": {"type": "date", "format": "MMMM D, YYYY", "required": true}
  },
  "pages": [
    {"id": "purpose", "kind": "purpose", "title": "Why we ask", "notes": "The presses are old and stop often."},
    {"id": "cost", "kind": "cost", "title": "Cost comparison", "examples": ["company/cost-slide.svg"]}
  ]
}
```

| 键 | 内容 |
|---|---|
| `fields` | 数据字段，和[模板](templates.md)一样：`text`、`number`、`money`、`date` 或 `boolean`，以及写法（货币、小数位、后缀、日期格式、语言区域） |
| `pages` | 按顺序。`kind` 为 `purpose`（目的）、`current_state`（现状）、`proposal`（提案）、`cost`（费用）、`effect`（效果）、`risk`（风险）或 `approval`（审批事项）；`title` 由人填写；`notes` 是交给模型的要点，不会画出；`examples` 是给模型看的示例页 |
| `theme` | 只用值表示的公司外观：按名称的颜色、字体、大小 |
| `margin`、`align_tolerance` | 文字和图片周围的留白（默认 32），以及两条边相距多近就必须相等（默认 4；0 表示不检查） |
| `allow_literals` | 含数字但可以原样书写的文字，如 `ISO 9001` |

`deck_id`、`deck_title`、`page_title`、`page` 和 `pages` 是每页都能显示的内置字段。每种页面都有一段简短说明和一个起始页（标题带、正文和带 `{{page}} / {{pages}}` 的页脚），会交给模型；起始页在任何画布上都能通过所有检查。

`docsvg compose deck --extract-style slide.svg` 读出用 docsvg 转换的公司幻灯片所用的颜色和字体，按使用次数排序，并附上一个候选 `theme`。如果幻灯片本身不能发给模型，只发送这些值；使用前请人工确认。

## 数字来自数据 {#numbers}

检查会查看每个元素的 `text` 和 `alt`，以及页面 `meta` 的标题和描述，`{{...}}` 和 `allow_literals` 中的内容除外。下列内容视为直接写出的数字：

- Unicode 视为数字的字符：半角和全角数字、罗马数字（Ⅲ）、带圈数字（①）、分数、上标和 〇，连同数字之间的分隔符（`1,980`、`3.5`、`2027-04-01`）、前面的货币符号和后面的百分号；
- 汉字数字后面紧跟金额、时间或数量的单位：円、年、か月、件、台、割、倍或百分号（`一億二千万円`、`三年`）。

普通词语中的汉字数字（一部、統一、万一）不算。标题没有例外：带编号的标题从 `{{page}}` 取编号，必须写出某个数的标题把这个数放进数据或 `allow_literals`。如果直接写出的值正是某个字段的值，提示会给出应改写成的绑定（`{{b_initial}} (¥64,000,000)`）。

报告列出每页显示的每个值、显示它的元素和来源（`data`、`default` 或 `built-in`），`pages/NN-ID.model.json` 保留模型所写的页面，包括其中的绑定。

## 检查并发回的内容 {#checks}

| 代码 | 发回的情况 |
|---|---|
| `literal-number` | 正文自己写了数字、日期或金额 |
| `undefined-field`、`invalid-binding`、`missing-value` | 绑定不指向任何字段、没有闭合，或指向数据中没有值的字段 |
| `schema` 和 [compose 的代码](compose.md#validate) | 回答不是 visual spec，或引用了不存在的 id 或图片 |
| `text-overflow`、`text-clipped` | 用已安装字体画出的行超出或被截断在框外 |
| `missing-glyph` | 没有已安装的字体能画某个字符 |
| `overlap` | 两个框部分重叠；一个完全在另一个里面（例如卡片上的文字）没有问题 |
| `outside-margin` | 文字、图片或带文字的形状离边缘比 `margin` 近，或任何东西超出画布；没有文字的色带和背景可以到达边缘 |
| `misaligned` | 两条边（左边和上边；非文字的框之间还有右边和下边）相距小于 `align_tolerance` 却不相等 |

重叠和边用[工作区](workspace.md)的查询在画出的页面上测量。重叠和对齐的发现一次最多发回 12 条，其余只计数。完全没有安装字体时，`no-fonts` 警告说明画出的文字无法检查，改由布局的估算来判断。

## 循环 {#loop}

每一页都经过与 `visual_spec::generate` 相同的重试循环，最多 `--max-attempts` 次（默认 3）。请求包含：

- `instruction`：页面的 `notes`，原样；
- `context`：deck、页面（种类、页码、标题、该种类要表达的内容）、画布、主题、留白和容差、每个字段及其绑定和将被画出的值、检查所用的规则、起始页、页面的示例（示例 `.json` 必须是有效的 spec；`.svg` 以文本给出，最多 256 KiB）；
- 重试时还有 `previous_output`、`diagnostics`（各带说明如何修改的 `hint`），以及能画出时画出页面的 `rendered_png`。

`--page ID` 输出第一个请求；`--check FILE` 检查一个回答，以 JSON 输出发现和下一个请求，用 `--png` 写出图片，回答被发回时以状态 1 退出。

## 文件和报告 {#report}

| 文件 | 内容 |
|---|---|
| `pages/NN-ID.svg`、`.png`、`.sidecar.json` | 每个通过的页面，与 [compose](compose.md) 写出的相同 |
| `pages/NN-ID.spec.json`、`.model.json` | 填入值后画出的 spec，以及模型所写的带绑定的 spec |
| `deck.pptx` | 所有页面，重建为 PowerPoint 可编辑的形状、文本框、组和连接线；`--pictures` 则把每张幻灯片写成一张图片 |
| `deck.pdf` | 所有页面，各为一张 96 dpi 的图片 |
| `deck.report.json` | 每次尝试及其发现、每个值及其来源、PPTX 中仍可编辑的内容（`editable`）和变成图片的内容（`pictures`，含幻灯片和原因），以及 `known_limits` |

只有所有页面都通过时才写出整套幻灯片的文件；通过的页面和报告总会写出。报告中的路径是相对路径，也不记录时间，因此同样的 deck、数据和回答会得到同样的文件，报告也一样。`known_limits` 每次都会说明：PowerPoint 的连接线不粘在形状上，PDF 是图片，主题不是幻灯片母版，数字检查找不到什么，以及检查只测量布局、不判断内容是否正确。

## 修订已完成的文稿 {#revise}

评审之后重新生成整套文稿，会连没人提到的页面也改掉。`--revise` 只把已接受的意见应用到完成的文稿上：只有意见点名的元素会改变，docsvg 还会确认其他内容没有变化（Issue [#502](https://github.com/ryusui-hiro/document-svg/issues/502)）。

```bash
docsvg compose deck deck.json --data data.json \
  --revise requests.json --from out --answers changes.json --output out-2
```

```json
{
  "revision_version": "1.0",
  "deck": "press-line-renewal",
  "requests": [
    {
      "id": "r-cost-note",
      "page": "cost",
      "elements": ["note"],
      "remark": "Say what the comparison means before the amounts.",
      "accepted_by": "Finance lead",
      "source": {"start_seconds": 61, "end_seconds": 68}
    }
  ]
}
```

| 键 | 内容 |
|---|---|
| `page`、`elements` | 页面的 ID，以及意见可以修改的元素 ID（见 `pages/NN-ID.model.json`）。分组代表其中的所有元素。 |
| `remark` | 要改什么（文字说明） |
| `accepted_by` | 由谁接受。没有名字的请求会被拒绝；docsvg 不核实这个名字。 |
| `allow_field_changes` | 设为 `true` 时，文字可以显示与现在不同的数据字段。默认为 `false`。 |
| `source` | 可选：意见的来源。会交给模型，并写入记录。 |

`docsvg compose deck --revision-schema` 会输出 schema（`schemas/deck-revision-1.0.schema.json`）。模型返回的是修改列表，而不是整个页面：

```json
{"changes": [{"op": "set_text", "id": "note", "text": "The lowest total wins. Over {{period}} that is {{recommended}}: {{b_total}}, against {{a_total}} and {{c_total}}."}]}
```

`op` 为 `set_text`、`set_style` 或 `set_placement`。`--answers` 按页面存放这些列表，每次尝试一个。自行调用模型的应用可以在 `--revise` 和 `--from` 之外加上 `--page ID` 输出请求，再用 `--check FILE` 逐个检查回答。

[页面的所有检查](#checks)都会执行，以下情况也会退回：

| 代码 | 退回的情况 |
|---|---|
| `outside-request` | 修改了该页请求中没有的元素，或增删元素、修改主题 |
| `changed-value` | 文字显示的数据字段发生变化或减少 |
| `unanswered-request` | 某个请求没有带来任何变化 |
| `changed-other` | 其他元素移动了或画法变了，例如网格中的相邻元素 |
| `covers-other` | 元素被移到请求之外的元素上 |
| `protected-change`、`protection-unverified` | 被修改元素之外的像素有变化，或无法比较 |

`--output` 必须是没有文稿的文件夹，因此旧版本会保留。其中会写入文稿的全部文件和修改记录：

| 文件 | 内容 |
|---|---|
| `deck.revision.json` | 每个请求由谁接受、修改前后的值；每个被退回的回答及原因；每页前后两幅图的 SHA-256 和像素比较 |
| `deck.revision.md` | 供人阅读的同样内容 |

没有请求的页面与原文件逐字节相同。如果某页始终未通过，记录会写明，并且不写出文稿文件。

> [!NOTE]
> docsvg 在询问模型之前会重新绘制已完成的文稿，若有页面不同就以 `base-changed` 停止。数据、文稿文件、图片或 docsvg 版本在此期间改变时会出现这种情况。请先重新生成文稿。

需要增加或删除元素的意见不属于修订。没有用真实模型运行过：模型有多大比例只改指定的元素尚不清楚。

### 从评审标注生成请求 {#revise-annotations}

请求可以来自文稿文件上的[标注](annotations.md)，例如从[会议录像](meeting-remarks.md)导入、并由人在[会话](sessions.md)中批准的意见：

```bash
# Index the reviewed file, then turn what people accepted into requests
docsvg manifest out/deck.pptx --output anchors/v1
docsvg annotate revision-requests notes.json --manifest anchors/v1/manifest.json \
  --deck out --output requests.json

docsvg compose deck deck.json --data data.json \
  --revise requests.json --from out --answers changes.json --output out-2

# Carry over the annotations that were not applied
docsvg manifest out-2/deck.pptx --output anchors/v2
docsvg annotate reanchor notes.json --from anchors/v1/manifest.json \
  --to anchors/v2/manifest.json --revised out-2 --output notes-v2.json
```

状态为 `accepted` 或 `corrected`、评审记录写明由谁决定、有评论，并且位置落在页面元素上的标注会成为请求。docsvg 自己不接受任何意见。应用之前请先阅读 `requests.json`：可以缩小 `elements` 的范围，或设置 `allow_field_changes`。没有成为请求的标注会连同原因一起列出：

| 原因 | 情况 |
|---|---|
| `not-decided`、`rejected` | 还没有人决定，或已被拒绝 |
| `no-name`、`no-remark` | 评审记录没有姓名，或没有评论 |
| `not-found`、`no-element` | 在文件中找不到该位置，或该处没有元素 |
| `whole-page` | 覆盖了页面的所有元素：请自行指定要修改的元素 |

有已接受的标注未成为请求时，退出码为 1。交给模型的内容不包含人名。在 `deck.pptx` 中按形状名称查找元素；在 `deck.pdf` 以及单页的 SVG 或 PNG 中按位置查找。文件必须是 docsvg 写出的原文件：用 PowerPoint 重新保存后哈希会改变，因此会被拒绝。

加上 `--revised` 后，已应用的标注不会进入新的标注文件；它们仍保留在旧文件和修改记录中。其他标注会保留评审状态一并转移。

要用来源文档核对修订后文稿中的说法，请让模型以[有依据的回答](grounded-answers.md)的形式列出这些说法，然后运行：

```bash
docsvg annotate verify-answer claims.json --manifest anchors/source/manifest.json
```

docsvg 不会自行生成这份说法列表。

## Structured Outputs 与未验证的内容 {#unverified}

visual spec 的 schema 使用 `oneOf`、带 `if` 的 `allOf`、`propertyNames`、以 id 为键的映射（`placement`、`assets`、主题的 `colors`）以及可省略的属性，而文档所述的 Structured Outputs strict 子集都不接受。要做成 strict schema，就得把每个映射改成数组，把每个可省略的属性改成可为 null 的必填项，等于要同步维护第二种格式。因此 docsvg 不使用 `strict` 请求 spec，由自己验证并重试；当 schema 中这些结构消失时会有测试失败，提醒重新考虑这个决定。以下内容没有用真实的模型或 API 验证：

- API 在非 strict 模式下是否接受这个 schema，或是否接受由它派生的 strict schema；
- 一张页面 PNG 要多少图像 token，发送几张最合适：报告记录每张图的像素尺寸和字节数，请按每次尝试记录 API 返回的用量来测量；
- 即使有规则，模型仍会写出数字的频率，以及一页需要几次尝试；
- 只发送提取出的颜色和字体、而不发送公司幻灯片时，外观是否足够接近。

## 注意事项 {#pitfalls}

> [!WARNING]
> 检查只做测量，不做判断。通过的页面仍可能说错，或把正确的数字放在错误的标题下。提交前请阅读页面和报告中的 `values`。

> [!WARNING]
> PowerPoint 的连接线不粘在它连接的形状上，标签是单独的文本框。在 PowerPoint 中移动框，箭头会留在原处；请修改页面的 spec 后重新生成。

> [!WARNING]
> 文字用这台机器上的字体检查。请在装有 deck 字体的机器上运行检查，否则这里通过的页面在别处可能放不下。

> [!WARNING]
> 用文字写出的数（`twelve`、`十二`）不会被找到。请在请求中保留规则，并阅读每页的 `model.json`。

## 相关页面 {#related}

- [用可视化规格生成图](compose.md)：每页所用的 spec，以及各格式保留什么。
- [用数据生成制作物的模板](templates.md)：字段、带类型的值和绑定。
- [用于推理的可视化工作区](workspace.md)：重叠和对齐检查背后的几何查询。
- [用于 AI 提示词的 SVG](ai.md)：few-shot 示例，以及检查模型写出的内容。
- [从 OpenAI Responses API 使用 docsvg 的工具](responses-api.md)：从调用 API 的应用运行 docsvg 的工具。
