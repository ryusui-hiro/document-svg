# 多个模型标注的比对

`docsvg annotate compare` 把多个模型（或人）对同一文档给出的标注和回答按位置对齐，只把不一致的地方交给人看（issue [#441](https://github.com/ryusui-hiro/document-svg/issues/441)）。给它两个或更多标注 sidecar 或有据回答，它在手头的版本上逐一解析，按位置建立对应，把每个位置归入 `agree`、`disagree` 或 `only_in`；无法解析的和在其他版本上做的单独列出。

它不替你做决定，也不按多数表决：两个模型说 `error`、一个说 `ok`，这是分歧，而不是采纳 `error`。`agree` 表示各输入在同一位置说了同样的话，不表示说得对。只有 `disagree` 和 `only_in` 进入审阅队列，作为未决定的提议，决定仍由[会话](sessions.md)中的人做出。

## 开始之前 {#before}

- 2.3.0 之后的 docsvg，或本仓库的检出。参见[安装](installation.md)。
- docsvg 读取后的文档：`docsvg manifest --output` 写出的文件夹，或文档文件本身（参见[锚点与标注](annotations.md)）。
- 关于该文档的两个或更多输入：在 `origin` 中写明 provider、model 和 run 的标注 sidecar（`schemas/1.0/annotation.schema.json`），或有据回答（参见[有据回答的核验](grounded-answers.md)）。它们如何产生无关紧要；docsvg 不调用任何模型。
- 仓库中手写的 fixture `tests/fixtures/annotation-compare/`：三个假模型在 `tests/fixtures/grounding/` 的虚构报价单上做的 sidecar、一个在其第二版上做的 sidecar，以及两个假的有据回答。

## 比对两个模型 {#quick}

<!-- tabs -->
### 命令行

```bash
docsvg annotate compare model-a.json model-b.json --input estimate-v1.md

# 写出报告、审阅队列和每页按颜色区分的叠加层
docsvg annotate compare model-a.json model-b.json model-c.json \
  --manifest anchors/estimate/manifest.json \
  --report comparison.json --review review.json --overlay compare-overlay

# 把分歧放入会话的审阅队列，由人决定
docsvg session open --manifest anchors/estimate/manifest.json \
  --session-id s-1 --level review --output s-1.json
docsvg annotate compare model-a.json model-b.json \
  --manifest anchors/estimate/manifest.json --session s-1.json --commands queue.json
docsvg session replay s-1.json queue.json \
  --manifest anchors/estimate/manifest.json --output s-1.json
```

### Rust

```rust
use document_svg::sdk::{self, compare, IndexOptions};

let document = sdk::index_path("estimate-v1.md".as_ref(), &Default::default(), IndexOptions {
    document_id: Some("fixture-estimate".into()),
    ..IndexOptions::default()
})?;
let inputs = ["model-a.json", "model-b.json"].map(|name| compare::CompareInput {
    name: name.into(),
    value: serde_json::from_slice(&std::fs::read(name).unwrap()).unwrap(),
});
let report = compare::compare(&inputs, &document.manifest, &document.indexes(),
                              &compare::CompareOptions::default())
    .map_err(anyhow::Error::msg)?;
for finding in &report.disagree {
    println!("{} on {}: {} items", finding.id, finding.page_id, finding.items.len());
}
let queue = compare::review_set(&report); // 未决定的提议
```

### MCP

```json
{"name": "compare_annotations",
 "arguments": {"sidecar_paths": ["model-a.json", "model-b.json"],
               "input": "estimate-v1.md", "review": true, "page": "page-0001"}}
```
<!-- /tabs -->

对 fixture 中的 `model-a.json` 和 `model-b.json`，输出如下：

```text
input 1: model-a.json (fixture/fake-model-a/run-a)
input 2: model-b.json (fixture/fake-model-b/run-b)
disagree cmp-f00b9bdc7601220f on page-0001 (mismatch)
  input 1 commissioning [fake-model-a]: {"label":"ok","value":null}
  input 2 b3 [fake-model-b]: {"label":"error","value":null}
only_in cmp-10969b38c38be55f on page-0001, nothing from input 2
  input 1 delivery [fake-model-a]: {"label":"ok","value":null} at "受注後４５日以内"
...
agree cmp-2ac7f0c9c1936083 on page-0001 (normalized)
  input 1 unit-price [fake-model-a]: {"label":"price","value":"1,200"} at "1,200 円"
  input 2 b1 [fake-model-b]: {"label":"Price","value":1200} at "1,200 円"
unresolved: input 1 lump-sum (ambiguous): "1 式" occurs 2 times on page-0001; add a prefix or suffix
unresolved: input 2 b6 (orphaned): "有効期限は発行日から６０日間" is not in the text of page-0001
set apart: input 1 old-revision: made on revision 29eac787… of the source, not b952dadf…; carry it over with docsvg annotate reanchor (reanchor_annotations) and compare again
2 agree, 1 disagree, 4 only in some inputs, 2 unresolved, 1 set apart; 2 of 2 input(s) compared on fixture-estimate; 6 item(s) for review.
```

全部一致时退出码为 0；还有需要人看的内容（分歧、单方面的发现、无法解析的标注或被单独列出的内容）或文件无法读取时为 1，错误信息会说明原因。

## 位置如何对应 {#matching}

所有标注都用标注解析器解析，因此指向同一单元格的引文、元素 id 和矩形可以对上。同一页上来自不同输入的两项，按以下顺序判断是否为同一位置：

| 方法 | 条件 |
| --- | --- |
| `text` | 两者都有文本范围（引文、文本位置、文本元素），且范围至少重叠 `--text-overlap`（共有字符数 ÷ 任一方包含的字符数，默认 0.5）。两者都有文本时只看这一条：同一段落中的两个短语是两个位置，而不是同一个元素 |
| `element` | 否则，两者指向同一组元素（元素 id，或恰好框住该元素的矩形） |
| `region` | 否则，两者的矩形至少重叠 `--iou`（交集 ÷ 并集，默认 0.5） |

一个发现中每个输入最多一项，且其中任意两项都相互对应：相邻项的链条不会把不重叠的两个位置连在一起。默认值取自 fixture：两个模型指向同一位置时重叠为 0.56 到 1，不同位置之间为 0。版面更紧或更松的文档可能需要其他值。报告中的 `pairs` 给出每个对应项对的方法和重叠程度。

## 内容如何比较 {#statements}

一项所说的内容是它的 `label` 和 `value`；两者都没有时是 `comment`。不比较 `kind`。有据回答的主张按其 `values`（带单位的数值）比较，没有时按主张文本比较，不包括核验状态。

| `statement` | 条件 |
| --- | --- |
| `exact` | JSON 相同 |
| `normalized` | 经过 Unicode NFKC、[有据回答](grounded-answers.md#normalization)的空白规则、转小写并去掉末尾标点后相同；去掉 `,` 和 `_` 后是数字的文本按该数字比较（`"1,200"` 即 `1200`） |
| `mismatch` | 其他情况 |

然后归类发现：

| 分组 | 条件 |
| --- | --- |
| `agree` | 每个参与比对的输入在该处都有一项，且为 `exact` 或 `normalized` |
| `disagree` | 有两项或以上，且为 `mismatch` |
| `only_in` | 部分参与比对的输入在该处没有内容（`missing` 列出它们） |

解析结果为 `orphaned`、`ambiguous`、`invalid` 或 `unsupported` 的标注，以及未通过核验的主张，连同原因列入 `unresolved`。为其他文档、在其他版本（`sourceSha256`）或其他渲染上做的整个输入或单个标注，连同原因列入 `setApart`；请先用 `docsvg annotate reanchor` 迁移。JSON 相同的第二个输入作为 `duplicate` 单独列出。

## 报告与审阅队列 {#report}

报告（`schemas/1.0/annotation-comparison.schema.json`）按输入 JSON 的 SHA-256 排序编号，因此输入的先后顺序不会改变报告的任何字节。每一项都保留输入的 `origin`（provider、model、run id）、选择器和正文、矩形、元素、文本范围以及该处文档自身的文字。发现的 id 是 `cmp-` 加上由页面、各项的输入和标注 id 算出的 16 位十六进制数；不读取时钟。

`--review`（MCP 中为 `review`，Rust 中为 `review_set`）把审阅队列写成标注 sidecar：`disagree` 和 `only_in` 的每一项各对应一个未决定（`needs_review`）的提议，保留 origin，分歧的一方用 `conflictsWith` 指向另一方。`--session` 加 `--commands`（MCP 中为 `session`，Rust 中为 `review_commands`）针对会话当前的版本和显示写出 `propose` 命令；用 `docsvg session replay` 应用，由人在会话中批准或拒绝。提议从不覆盖人做的或决定过的内容，因此再次比对、再次入队也会保留所有决定。`--overlay DIR` 为每个有发现的页面绘制叠加层：`agree` 绿色，`disagree` 红色，`only_in` 暗黄色，因都未决定而全部为虚线。

## 注意事项 {#pitfalls}

> [!WARNING]
> `agree` 不等于“正确”。两个模型可能在同一个误读上一致。自信的错误答案只有在另一个模型看了同一位置并说了不同的话时才会显现。

> [!WARNING]
> 内容按字符串和数值比较。拼写不同的标签（`error` 和 `ng`）或措辞不同的评论属于需要人阅读的分歧，而不是判定其中一方有误。有标签或数值时不比较评论。

> [!WARNING]
> 其他版本的输入只会被单独列出，不会被迁移。请先用 `docsvg annotate reanchor` 迁移再比对；混用版本会在相同坐标上比较不同的文字。

> [!WARNING]
> 阈值仅根据仓库中的 fixture 确定。真实模型之间的一致率，以及适合其他类型文档的阈值，这里都没有测量：没有运行任何模型。

## 相关页面 {#related}

- [锚点与标注](annotations.md)：sidecar、选择器、解析、叠加层和重新锚定。
- [有据回答的核验](grounded-answers.md)：比对前先核验的带引用主张。
- [标注会话](sessions.md)：审阅队列和人的决定。
- [功能一览](capabilities.md)：各运行时中的 `annotation_compare` 操作。
