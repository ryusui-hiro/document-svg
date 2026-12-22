# 改进目标与成绩单

`docsvg goal score` 按照人写的目标文件为一次变更打分：用默认选项转换目标中的语料，按种类统计警告，把页面与参考图片比较，运行 kernel-eval 比较，并读取 docsvg 自身的安全上限，然后对照基准成绩单把每个值标为 `improved`（改进）、`unchanged`（不变）或 `worse`（变差）。任何一项变差，整个变更就被拒绝。长时间运行的代理（例如在 Persistent mode 下工作数小时的代理）可以在每次变更后调用它，只保留被接受的变更。

成绩单不含时间、绝对路径、主机名等与本机环境有关的值：相同的目标文件、文件、构建和选项得到相同的字节。docsvg 不运行目标中写的任何命令，也不调用模型。测试结果和变更消耗的 token 数按调用方报告的记录，docsvg 既不测量也不估算。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或本仓库的检出。参见[安装](installation.md)。
- 与语料放在一起的目标文件：其中的路径都相对于目标文件，且不能离开它所在的文件夹。`docsvg goal schema` 输出 JSON Schema，与仓库中的 [`schemas/improvement-goal-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/improvement-goal-1.0.schema.json) 相同。
- 语料中只放公开样例或自己制作的文件。代理读到的内容可能被发送给它的模型；不要放入机密文档。

## 为变更打分 {#quick}

仓库中的合成目标 `tests/fixtures/goal/goal.json` 要求画出一个小型 draw.io 流程图中的两个库图形（没有模板时它们是占位符），同时 CSV 表格的输出、一个曲线展平 kernel 和安全上限都不能变差。

```bash
mkdir -p cards
# 1. 第一份成绩单是基准：所有值都记录为 new
docsvg goal score tests/fixtures/goal/goal.json --label base --output cards/0000.json

# 2. 变更之后：重新构建，自己运行必需的检查，再打分
cargo test --workspace && result=passed || result=failed
# 如有 API 报告的本次变更 token 数，用 --tokens N 传入
docsvg goal score tests/fixtures/goal/goal.json --baseline cards/0000.json \
  --label "$(git rev-parse --short HEAD)" --check unit-tests=$result \
  --output cards/0001.json

# 3. 以 Markdown 列出变动的值，用于 PR 草稿
docsvg goal table cards/0001.json

# 4. 趋势，以及是否应当停止
docsvg goal history tests/fixtures/goal/goal.json cards/*.json
```

第一条命令输出成绩单，并在标准错误输出中显示：

```text
baseline: 0 improved, 0 unchanged, 0 worse, 4 new
  no baseline: every value is recorded as the first measurement
```

`--tokens` 接收你为该变更统计的数字（参见[测量并记录成本](#cost)）；不知道时省略。退出状态：`baseline`、`accepted` 或 `no_change` 为 0；`rejected` 或 `incomplete` 为 1；目标、文件或基准被拒绝时为 3，此时不做任何测量。

## 目标文件 {#goal}

```json
{
  "format": "document-svg/improvement-goal",
  "version": "1.0",
  "id": "drawio-library-shapes",
  "items": [
    {"id": "flow-drawio", "kind": "conversion", "role": "target",
     "input": "corpus/flow.drawio",
     "references": [{"page": 1, "png": "refs/flow-1.png"}],
     "warning_kinds": [{"id": "library_shape", "contains": "comes from a shape library"}],
     "done_when": {"max_warnings": 0, "min_structure": 0.99}},
    {"id": "parts-csv", "kind": "conversion", "role": "guard",
     "input": "corpus/parts.csv", "unchanged_output": true},
    {"id": "flatten", "kind": "kernel_eval", "role": "guard", "plan": "kernel/plan.json",
     "base_kernel": "flatten.adaptive@1", "candidate_kernel": "flatten.adaptive@1"},
    {"id": "limits", "kind": "safety_limits", "role": "guard"}
  ],
  "required_checks": [{"id": "unit-tests", "description": "cargo test --workspace, run by the caller"}],
  "stop": {"max_changes": 20, "max_consecutive_rejections": 3, "max_tokens": 2000000}
}
```

| 项目种类 | 需要指定 | 测量内容 |
|---|---|---|
| `conversion` | `input`；可选 `sha256`（输入必须是这个版本）、`references`（每页一个 PNG 或 JPEG）、`warning_kinds`、`unchanged_output`、`similarity_tolerance`、`done_when` | 用默认选项转换：状态、源格式、页数、警告总数与各种类数量、页面的 SHA-256，以及与每张参考图片相比的像素、结构（SSIM）、轮廓和不透明度 |
| `kernel_eval` | `plan`；`ID@VERSION` 形式的 `base_kernel` 与 `candidate_kernel`；可选 `sha256` 与 `base_report`（在基准提交上由 `docsvg kernel-eval run` 写出的报告） | 用本构建运行计划，并以质量优先的 `kernel-eval compare` 比较候选与基准 |
| `safety_limits` | 不指定其他内容；始终是 guard | 每个运行时的每个上限（默认值与最大值），以及让字体轮廓和 draw.io 源不进入输出的默认值 |

`role` 为 `target`（要改进的）或 `guard`（不能变差的）。两者变差都会拒绝变更；区别在于目标完成只要求 target 完成。一条警告计入其包含的 `contains` 文本的第一个种类，都不匹配时计入 `other`。

## 测量内容与判定 {#metrics}

| 规则 | 指标 | 判为变差的情况 |
|---|---|---|
| `lower_is_better` | `warnings.total`、`warnings.<kind>`、`warnings.other` | 数量增加 |
| `higher_is_better` | `page.N.pixels`、`page.N.structure`、`page.N.edges`、`page.N.alpha` | 下降超过 `similarity_tolerance`；缺少的页面为 `null`，视为最差值 |
| `must_not_change` | `source_format`、`pages`、启用 `unchanged_output` 时的 `output.sha256`、与隐私相关的默认值 | 有任何变化 |
| `must_not_increase` | 所有上限 | 被提高，或有界的上限变为无界；降低时为 `changed`，不算改进 |
| `conversion_status` | `conversion.status` | `ok` 变为 `failed` |
| `kernel_eval_status` | `kernel_eval.status` | 为 `rejected` 或 `refused`（无论有无基准），或从 `accepted` 降为 `no_change` |
| `recorded` | 未启用 `unchanged_output` 时的 `output.sha256`、kernel-eval 各配对的判定、报告摘要 | 从不判定，只显示 |

数值四舍五入到小数点后六位。一个项目只要有一个指标变差就是 `worse`；至少一个改进且没有变差为 `improved`；否则为 `unchanged`；基准中没有的项目为 `new`。成绩单的 `status`：

- `rejected`：有项目变差，或必需的检查失败。一种格式变好、另一种变差的变更会被拒绝；`kernel-eval compare` 拒绝的 kernel 候选（例如只靠降低质量变便宜的候选）也会被拒绝。
- `baseline`：没有给出基准，且没有失败。
- `incomplete`：没有变差，但有必需的检查未报告。
- `accepted`：至少一个项目改进，且没有变差。
- `no_change`：没有任何变动。

当所有带 `done_when` 的 target（以及所有在 `accepted` 时算完成的 `kernel_eval` target）都完成时，`done` 为 true。转换 target 在警告不超过 `max_warnings`、且每个有参考图片的页面都达到 `min_pixels`、`min_structure` 和 `min_edges` 时完成。

## 必需的检查 {#checks}

目标按 id 列出检查（`required_checks`），说明是写给人看的。docsvg 从不运行它们：目标文件是数据，如果有字段能写命令，任何能编辑目标的人都能在打分的机器上运行任意程序。请自己（或让代理）运行检查，再用 `--check ID=passed` 或 `--check ID=failed` 传入每个结果。未传入的检查为 `not_reported`，变更最多是 `incomplete`；未知的 id 或其他状态会被拒绝。成绩单中的每个检查都标有 `"reported_by": "caller"`。

## 长时间工作的约定 {#agreement}

请把以下约定与目标一起，通过提示词或 `AGENTS.md` 交给代理：

1. 在专用分支上工作。不向 `main` push，不合并，不 force push。由人审查并合并。
2. 不编辑目标文件、语料、参考图片或 kernel 计划。修改过的目标文件不能作为基准（`goal_mismatch`），修改过的语料文件会被拒绝（`input_changed`）；若希望目标本身固定这些文件，也请写上 `sha256`。
3. 每次变更都对照最后保留的成绩单（先是基准，之后是最后一个 `accepted`）打分，把成绩单与变更一起提交（例如 `cards/NNNN.json`），被拒绝的变更不留在分支上。被拒绝的成绩单仍然保留，让历史显示尝试过什么。
4. 当 `docsvg goal history` 给出 `"stop": true`，或你自己的期限到了时停止（docsvg 不读取时钟）。
5. 最后留下一个 PR 草稿，说明中放入最后一份成绩单对照第一份的 `docsvg goal table`，以及历史的汇总。
6. 在任何影响工作副本之外的操作（push、PR、消息、通过工具写入）之前，先记录该调用的 `call_id` 及其结果，就像 [Responses API 指南](responses-api.md#call-log)中的 `--call-log` 那样，使重新发送的请求不会执行两次。

## 测量并记录成本 {#cost}

`cost.tokens` 是你用 `--tokens` 传入的数字；docsvg 既不统计也不估算 token。请使用模型 API 为处理该变更的请求所报告的数字，包括被拒绝的尝试：使用 OpenAI Responses API 时，就是每个响应的 `usage`（`input_tokens` 和包含推理 token 的 `output_tokens`）。请自己把一次变更的各个响应相加后传入。没有这个数字时省略 `--tokens`：历史会把该步骤计入 `steps_without_tokens`，而不是猜测。

`cost.tokens_per_improvement` 是报告的 token 数除以被接受的变更所改进的项目数。`docsvg goal history` 把每一步（包括被拒绝的）的 token 相加，再除以被接受变更的改进数，用来判断一次改进是否值得这个花费。价格因套餐和 effort 设置而异，也会变化，因此不要把它作为数字写进目标，而应把实际支付的每 token 单价与历史一起保存；不要断言没有测量过的成本。

## 历史与停止 {#history}

`docsvg goal history GOAL CARD...` 按打分顺序读取成绩单，输出：

- `steps`：状态、改进与变差的项目数、`done`、报告的 token 数，以及 `chained`（该步骤与它之前最后保留的成绩单比较时为 true）。
- `trends`：每个项目在各步骤的判定。
- `totals`：变更、接受、拒绝、无变化和未完成的数量，改进数，token 数，未报告 token 的步骤数，以及每次改进的 token 数。
- `stop`：当最后保留的成绩单为 `done`（除非 `when_done` 为 false），或达到 `max_changes`、`max_consecutive_rejections`、`max_tokens` 时为 true，并给出原因。

其他目标文件的成绩单会被拒绝。

## 未验证的内容 {#unverified}

- 托管的代理会把语料的哪些部分发送给模型。请从公开样例和合成 fixture 开始。
- 长时间模式如何中途停止，以及是否执行 token 预算：把 `max_tokens` 和 `max_consecutive_rejections` 当作自己的刹车，触发时在提供方一侧取消运行。
- 后台运行开始前的排队时间，以及它如何计入期限。
- 相似度是否与人的观感一致：它只比较本构建绘制的图与参考图片。

## 注意事项 {#pitfalls}

> [!WARNING]
> 带 `unchanged_output` 的 guard 会拒绝对该输出的所有变更，包括有意的变更。若变更就是要改变它，应由人更新目标并重新为基准打分，而不是由代理来做。

> [!WARNING]
> 检查结果和 token 数按报告接受。成绩单证明的是 docsvg 测量到的内容，而不是测试真的运行过；合并前请在 CI 中也运行它们。

> [!WARNING]
> 相似度是在手头构建绘制的图上测量的。用系统字体绘制的文字在其他机器上可能绘制得不同；参考页面中不要放文字，或在同一台机器上为基准和变更打分。

> [!WARNING]
> kernel 的成本是 `docsvg kernel-eval` 的抽象计数，不是 CPU 上的时间。参见 [kernel 的质量与成本](kernel-eval.md)。

## 相关页面 {#related}

- [用公开文件寻找转换缺陷](scout.md)：找出目标应当修复的问题。
- [kernel 的质量与成本](kernel-eval.md)：`kernel_eval` 项目所用的计划与质量优先的比较。
- [从 OpenAI Responses API 使用 docsvg 的工具](responses-api.md)：从自己的应用运行 docsvg，以及调用日志。
- [阅读转换报告](reports.md)：`conversion.json` 及其警告的含义。
- [CI 与 GitHub Actions](ci.md)：在工作流中运行同样的检查。
