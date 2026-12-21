# 有据回答的核验

`docsvg annotate verify-answer` 不借助任何模型，逐条核验语言模型就文档给出的回答（issue [#440](https://github.com/ryusui-hiro/document-svg/issues/440)）。模型把回答拆成若干主张，每条都标出它在文档中的依据位置：页、引用的原文、元素 id、矩形。docsvg 在手头的版本上逐一查找这些位置，找不到的依据连同原因一起剔除。

模型提出，docsvg 核验。判定只做字符串和数值的比对：`supported` 表示引用的原文确实出现在该版本的该位置，并包含主张中的数值；它不表示主张正确、完整或理解无误。“文档中没有记载”是合法的回答，报告为 `abstained`，而不是失败。

## 开始之前 {#before}

- 2.3.0 之后的 docsvg，或本仓库的检出。参见[安装](installation.md)。
- docsvg 读取后的文档：`docsvg manifest --output` 写出的文件夹（清单和元素索引，参见[锚点与标注](annotations.md)），或文档文件本身。
- 符合 [`schemas/1.0/grounded-answer.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/1.0/grounded-answer.schema.json) 的回答。Structured Outputs 的 strict 模式请用 `grounded-answer.strict.schema.json`：所有字段必填，可选值为 `null`，没有选择器的判别联合。`docsvg annotate answer-schema [--strict | --report]` 可输出这些 schema。
- 仓库中自制的 fixture `tests/fixtures/grounding/`：一份虚构的报价单和规格书（两个版本）、一份英文数据表，以及手写的假回答，包括正确、改写、虚构、错页、旧版本、歧义、改动数值、单位不符、无引用、推断和计算的主张。没有使用任何模型。

## 核验一个回答 {#quick}

<!-- tabs -->
### 命令行

```bash
# 先为文档建立一次索引；回答中写明文档 id
docsvg manifest estimate-v1.md --document-id fixture-estimate --output anchors/estimate

# 核验全部主张，保留通过的主张并绘出其依据
docsvg annotate verify-answer answer.json --manifest anchors/estimate/manifest.json \
  --kept kept.json --annotations evidence.json
docsvg annotate overlay evidence.json --manifest anchors/estimate/manifest.json \
  --page page-0001 --output evidence.svg --compose

# 或在内存中建索引，并以 JSON 输出报告
docsvg annotate verify-answer answer.json --input estimate-v1.md --json
```

### Rust

```rust
use document_svg::sdk::{self, grounding, IndexOptions};

let document = sdk::index_path("estimate-v1.md".as_ref(), &Default::default(), IndexOptions {
    document_id: Some("fixture-estimate".into()),
    ..IndexOptions::default()
})?;
let answer: grounding::GroundedAnswer =
    serde_json::from_slice(&std::fs::read("answer.json")?)?;
let report = grounding::verify(&answer, &document.manifest, &document.indexes());
for claim in &report.claims {
    println!("{} {}", claim.id, claim.status.name());
}
let kept = grounding::kept_answer(&answer, &report);
```

### MCP

```json
{"name": "verify_answer",
 "arguments": {"answer_path": "answer.json", "input": "estimate-v1.md", "kept": true}}
```
<!-- /tabs -->

对 fixture 回答 `tests/fixtures/grounding/answers/estimate-mixed.json`，它为每条主张输出一段，最后是：

```text
wrapped-line supported (1 of 1 citation(s) found)
  citations[0] on page-0001 (matched at level nfkc): "本見積の有\n効期限は発行日から３０日間です"
wrong-page wrong_page (0 of 1 citation(s) found)
  wrong_page at citations[0]: the quote is not on page-0001 but on page-0002
number-changed number_mismatch (1 of 1 citation(s) found)
  citations[0] on page-0001: "1,200 円"
  number_mismatch at values[0]: 12000 is not in the cited text
unsupported: 9 of 26 claim(s) supported, 1 inferred only, 16 not; 19 of 30 citation(s) found on fixture-estimate (2 page(s), 2 index(es)), 11 dropped
Supported means the cited text exists where cited; it does not mean the claim is true.
```

当每条主张都是 supported、或是引用均已找到的 inferred、或回答为 abstained 时，退出码为 0；否则或回答格式有误时为 1；文件无法读取时为 2。

## 回答的结构 {#answer}

| 字段 | 内容 |
| --- | --- |
| `document` | `documentId`（清单中的）和 `revision`（模型读取的版本，即清单的 `sourceSha256`） |
| `answerStatus` | `answered`，或不含主张的 `not_in_document` |
| `claims[]` | `id`、`text`、`kind`、`citations`、`values`、`computation` |
| `kind` | `quoted`（复述引文所说）、`computed`（由引用的数值按公式算出的数；必须有 `computation`）、`inferred`（模型自己的结论） |
| `citations[]` | `pageId`（`page-0001`）或 `page`（从 1 开始的物理页码），以及 `quote`（`exact`、`prefix`、`suffix`）、`elementIds`、`bbox`（页面点）或 SDK `selectors`；`documentId` 和 `revision` 默认取回答中的值 |
| `values[]` | 主张中给出的数值及其 `unit` |
| `computation` | `formula`（输入名、数值、`+ - * /`、括号）、`inputs`（名称、值、单位、引用）和 `result`（值、单位、`decimals`） |

`page` 是 `docsvg prompt` 和 `read_pages` 使用的从 1 开始的物理页码，不是印在页面上的页码。

## 核验内容 {#checks}

每条引用按以下顺序判定：

| 状态 | 条件 |
| --- | --- |
| `wrong_document` | 指向另一个文档 id |
| `stale_revision` | 引用（或回答）的版本不是文档的 `sourceSha256` |
| `invalid` | 没有页、页 id 与页码不一致、没有可查找的内容、引文为空 |
| `page_not_found` | 文档没有该页 |
| `element_not_found` | 引用的元素不在该页 |
| `quote_not_found` | 引文不在文档的任何一页 |
| `wrong_page` | 引文不在所引的页，而在别的页；`foundOn` 给出位置。引用不会被挪动 |
| `location_mismatch` | 引文在该页，但不在所引的元素、矩形或选择器之中 |
| `ambiguous` | 引文出现多次，prefix、suffix、元素或矩形都无法区分；`candidates` 列出候选 |
| `found` | 在所引位置恰好出现一次 |

然后逐条判定主张：所有引用都找到且数值都在其中时为 `supported`；否则取上表顺序中的第一个问题，或 `uncited`（没有引用的 quoted 主张或计算输入）、`number_mismatch`（`values` 或主张正文中的数值不在引文中）、`unit_mismatch`（数值在，但单位不同）、`computation_mismatch`（公式算不出结果）。`inferred` 主张最多为 `inferred_only`。一条主张若一个引用找到、另一个是虚构的，则不算 supported：找到的留在 `evidence`，另一个进入 `dropped`。

以下三种依据虽有文字，却不是当前的数值，各有单独的状态（[#503](https://github.com/ryusui-hiro/document-svg/issues/503)）：

- `struck_value`：数值在引文中只出现在被划掉的位置，如更正版文件划掉旧金额。元素索引在 `struck` 中记录被划掉的文字（见[锚点与标注](annotations.md)）：源格式给文字加删除线时（Word、PowerPoint、Excel、HTML、Markdown）为 `line-through`；像 PDF 那样由另一条细线从文字中部穿过时为 `stroke`，按与 `docsvg prompt` 相同的规则判定（基线上方 0.1 至 0.5 em，粗细不超过 1/4 em，两端距文字不超过 1 em），因此下划线和表格线不算删除线。`stroke` 是根据绘图的推测。把旧金额和新金额一起引用，也不会让旧金额变成当前值。
- `symbol_not_number`：引用处是表格中代替数值的记号：各种横线（`-`、`―`、`ー`）、`X` 或 `×`、`*`、点或省略号、`?`、`#`、`/`，或 `n.a.`、`n/a`、`nd`、`nil`、`NaN`。保密的 `X` 不是 0。
- `blank_cell`：引用的元素或框内没有文字，如空白单元格；引用上会标注 `blank`。

记号的含义由文件的图例决定，docsvg 不作推测。用 `--legend` 传入（JSON 对象，空白单元格的键为 `""`），理由中会以 `meaning` 附上：

```bash
echo '{"X": "保密", "-": "不适用", "": "未调查"}' > legend.json
docsvg annotate verify-answer answer.json --manifest anchors/stats/manifest.json --legend legend.json
```

在 Rust 中，向 `grounding::verify_with` 传入带图例的 `VerifyOptions`。

## 引文的比对方式 {#normalization}

引文分四个层级查找，最先找到的层级记为 `matchLevel`，并在 `documentText` 中给出文档自身的原文。回答中的引文绝不改写。

| 层级 | 规则 |
| --- | --- |
| `exact` | 逐个码位一致 |
| `whitespace` | 去掉紧邻 CJK 字符（汉字、假名、CJK 标点、全角形式）的空白，因为中文和日文换行时不加空格；其他连续空白（含换行）视为一个空格 |
| `nfkc` | 去掉不可见的格式字符（U+00AD、U+200B、U+200C、U+200D、U+2060、U+FEFF），并转为 Unicode NFKC：`４５` 即 `45`，`ﬁ` 即 `fi`，`℃` 即 `°C` |
| `hyphenation` | 行末字母后、下一行以小写字母开头的连字符连同换行一起去掉：`speci-` / `fication` 即 `specification` |

在任何层级，匹配都不能把一个数截断：`48,000 円` 不会在 `3,448,000 円` 中被找到。大小写、其他破折号、引号和数字分组从不等同。数值在 `hyphenation` 层级之后读取：数字、可选的千位逗号和小数部分；`A-1`、`IP54`、`Q-2026-0042` 这类标识符中的数字不算数值。单位紧跟数值（可隔空格）且后面不再接字母时（`kW` 不是 `W`），或作为货币符号写在数值之前时，才算该数值的单位。

仅对百分数，若数字中没有空格且唯一的逗号后有一位或两位数字，则将该逗号视为小数点。原样引用 `0,25 %`，并填写 `value: 0.25` 和 `unit: "%"`。三位分组规则不变（`1,250 %` 表示 1250 %）。这并非自动识别地区格式；不同数值请分开放在不同单元格中，或在列举用的逗号后加空格。

PDF 可能为了调整字距而把一个数值分段绘制，索引中 `2,`、`0`、`5` 就成为以换行分隔的三个元素。只有当元素索引标明这些片段是同一个字符串时（`continuesPreviousText`：同一个 `TJ` 操作符，在同一基线上首尾相接地绘制），才把它们读作一个数值：按索引原样引用（`2,\n0\n5\n \n%`），并填写 `value: 2.05`。只引用其中一部分片段，不能作为这些片段单独拼出的数值（`5 %`）的依据。引用、文字范围和元素保持不变。由不同操作符绘制的文字、表格的列、以空格分隔的词不会被连接，其他格式也不会连接。

## 给模型的提示 {#prompting}

把各页以带 id 和位置的文本交给模型，要求按 schema 返回，并允许“文档中没有记载”作为回答：

```bash
docsvg prompt estimate-v1.md --mode outline --format json > pages.json
docsvg annotate answer-schema --strict > grounded-answer.strict.schema.json
```

```text
只依据下面的页面回答，返回符合 schema 的 JSON。
把回答拆成主张。每条主张写上给出的页码，把页面上的原文照抄到 quote.exact，
原文在表格单元格中时同时写上元素 id。经过计算时，kind 用 "computed"，写出公式并为
每个输入给出引用；页面没有直接写明的内容用 "inferred"。如果页面无法回答该问题，
返回 answerStatus "not_in_document"，不写任何主张。不要使用带删除线的数值
（~~如此~~），也不要把 X、-、… 等记号或空白单元格当作数值。
```

[用于 AI 提示词的 SVG](ai.md) 中也有同样的提示，与其他工具并列。

## 注意事项 {#pitfalls}

> [!WARNING]
> `supported` 不等于“正确”。它只说明引用的原文存在于该版本的该位置并包含主张中的数值。引用了正确的句子仍可能理解错误；含义是否正确、文档之外的事实都不核验。

> [!WARNING]
> 版本不一致只报告，不修复。在旧版本上作出的回答即使原文仍在，也是 `stale_revision`。请用新回答核验新版本，或省略 `revision`，在当前文本中查找引文。

> [!WARNING]
> PDF 可能把一个词分成多个文本元素绘制，元素索引在它们之间放入换行。`whitespace` 层级把这个换行视为空格，因此页面把 `Val` 和 `ve` 分开绘制时，`Valve` 找不到；请按索引中的文本引用，或引用元素 id（参见[一个词分成多个文字元素时](annotations.md#split-quote)）。

> [!WARNING]
> 矩形与按字号估算的文本矩形比较，容差 2 点。表格单元格和文本行请用元素 id，矩形只用于区分重复的原文。

> [!WARNING]
> 没有引文的 citation 只以所列元素的文字为依据。不相邻的元素作为各自独立的片段处理，它们之间未列出的文字不算依据，一个元素中的数字与另一个元素中的单位也不会拼成 `12 mm`。请列出数值所在的全部元素。

> [!WARNING]
> 某个模型在 strict 模式下是否接受这个 schema、实际引文会有多少变化，这里都没有验证：没有运行任何模型，fixture 是手写的假回答。

## 相关页面 {#related}

- [锚点与标注](annotations.md)：核验所用的清单、元素 id、选择器和叠加图。
- [用于 AI 提示词的 SVG](ai.md)：`docsvg prompt`、`read_pages` 以及只读的 `verify_answer` 工具。
- [机器人作业卡](work-cards.md)：在文档上与有类型的值核对的依据。
- [功能一览](capabilities.md)：各运行时中的 `grounded_answer` 操作。
