# kernel 的质量与成本

`docsvg kernel-eval` 在 SVG 用例上按参数扫描运行小型几何 kernel（曲线分段、简化、路径数据压缩、渲染），把每个输出与独立的参考比较，统计每次运行的成本，并以表格和 Pareto front 给出两者的取舍。候选 kernel 在相同用例上与基准 kernel 比较，先判定质量：只因输出变差而变便宜的候选会被拒绝。

docsvg 统计的成本是确定性的：输入输出的点数和线段数、字节数、像素数，对插桩的 kernel 还有抽象指令数和分配次数。它们不是任何 CPU 上的周期或时间。在硬件、模拟器上测得的数值，或 llvm-mca 等静态分析器的估计值，从你编写的 trace 导入，按种类分开保存；docsvg 不测量也不验证它们。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或本仓库的检出。参见[安装](installation.md)。
- 根元素以 `mm`、`cm` 或 `in` 声明尺寸的 SVG 用例；未声明的用例要在计划中给出比例。不会猜测尺寸。
- `docsvg kernel-eval schema` 输出 JSON Schema，即仓库中的 [`schemas/kernel-eval-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/kernel-eval-1.0.schema.json)，描述计划、报告、比较以及测量 trace 的两种行。

## 运行计划 {#quick}

<!-- tabs -->
### 命令行

```bash
# 内置的 kernel 及其参数
docsvg kernel-eval kernels

# 每个 kernel 在每个参数点、每个用例上运行：report.json 和 pareto.svg
docsvg kernel-eval run plan.json --output out

# 导入在别处测得的数值（JSON Lines），拒绝其他构建或版本
docsvg kernel-eval import out/report.json trace.jsonl --output out/measured.json

# 候选与基准比较，质量优先（被拒绝时退出状态为 1）
docsvg kernel-eval compare out/report.json --base-kernel flatten.uniform@1 --candidate-kernel flatten.adaptive@1
```

### Rust

```rust
use document_svg::kernel_eval::{chart, compare, evaluate, to_json};

let plan = std::fs::read_to_string("plan.json")?;
let report = evaluate(&plan, std::path::Path::new(".")).map_err(|r| format!("{r:?}"))?;
std::fs::write("report.json", to_json(&report))?;
std::fs::write("pareto.svg", chart(&report))?;
let verdict = compare(&report, &report, Some("flatten.uniform@1"), Some("flatten.adaptive@1"))
    .map_err(|r| format!("{r:?}"))?;
println!("{}: {}", verdict.status, verdict.reasons.join("; "));
```
<!-- /tabs -->

用仓库的 fixture 计划运行 `run`，每行输出一行，并列出 front。在密集用例上：

```text
row                                          status  accept  hausdorff_mm  area_err  iou       topo  points  ops    ...
flatten.adaptive@1/dense/tolerance=0.02      ok      pass    0.016324      0.000284  0.999094  0     576     18088
flatten.adaptive@1/dense/tolerance=0.05      ok      pass    0.039532      0.000713  0.997803  0     368     11848
flatten.adaptive@1/dense/tolerance=0.2       ok      fail    0.183673      0.002191  0.992165  0     188     6448
flatten.uniform@1/dense/steps=8              ok      fail    0.063195      0.000544  0.995082  0     228     8992
flatten.uniform@1/dense/steps=16             ok      pass    0.024902      0.000130  0.998615  0     452     17952
front flatten / dense: flatten.uniform@1/dense/steps=2, …, flatten.adaptive@1/dense/tolerance=0.005
  recommended: flatten.adaptive@1/dense/tolerance=0.05
```

成功时退出状态为 0，`compare` 拒绝候选时为 1，计划、trace 或比较被拒绝时为 3，此时不运行、不导入、不排序。fixture 位于 `tests/fixtures/kernel-eval/`：一个小圆、一个边界用例（浅曲线、比粗设置更细的狭条、退化曲线）、一个密集波形用例、一个坐标溢出为非有限数的用例，以及两份用于测试导入的虚构数值 trace。

## 计划 {#plan}

| 部分 | 内容 |
|---|---|
| `unit` | `mm`、`cm`、`m` 或 `in`。计划和报告中的所有长度都使用它；其他单位的长度会被拒绝，不做换算 |
| `reference` | 参考几何的精度 `flatten_tolerance`，以及参考栅格的像素边长 `raster_pitch` |
| `cases` | `id`、`purpose`、SVG（计划旁的文件 `svg` 或 `svg_inline`）、其 `sha256`（文档版本）、要评估的 `elements`（省略时为所有 path；没有 id 的 path 记为 `#N`），以及图纸未声明物理尺寸时的 `scale` |
| `kernels` | `id`、`version`、可选的 `expected_build`，以及每个参数（`tolerance`、`steps`、`epsilon`、`precision`、`pitch`）的取值和单位 `sweep` |
| `acceptance` | `max_hausdorff`、`max_area_error_ratio`、`max_length_error_ratio`、`min_raster_iou`、`max_topology_changes` |
| `objectives` | 默认值不合适时，各 family 的 front 所用的质量指标和成本指标 |
| `measurement` | 导入的行所需的 `min_samples`，以及样本离中位数多远会被列为离群值的 `outlier_mad` |

## kernel {#kernels}

内置 kernel 调用 docsvg 已在运行的代码：

| kernel | 代码 | 参数 | 计数器 |
|---|---|---|---|
| `flatten.adaptive` | fabrication 读取器的分段（`src/fabrication/extract.rs`） | `tolerance` | 插桩 twin |
| `flatten.uniform` | SVG 读取器的固定步长 Bézier 采样（`src/svg/geometry.rs`） | `steps` | 插桩 twin |
| `flatten.work_ir` | 工作 IR 按物理容差的分段（`src/work_ir/geometry.rs`） | `tolerance` | 仅输入输出 |
| `simplify.rdp` | 栅格描摹的 Douglas-Peucker 简化（`src/vectorize/contour.rs`），作用于每个闭合子路径的参考折线 | `epsilon` | 插桩 twin |
| `compact.path_data` | SVG 写出器的路径数据压缩（`src/svg/compact.rs`），读回并分段后判定 | `precision` | 仅输入输出 |
| `raster.resvg` | 渲染器，按像素间距渲染，并与自身在参考间距下的渲染比较 | `pitch` | 仅输入输出 |

同一 family 的 kernel 解决同一任务，共享一个 front。其他 kernel 可通过 Rust 的 `Kernel` trait 接入（`evaluate_with` 接收列表），使用相同的用例和相同的参考。

## 质量 {#quality}

参考不是任何一个 kernel：每段 Bézier 反复对半分割，直到控制点距弦不超过 `reference.flatten_tolerance`，因此曲线与参考折线的距离在此范围内。每行按元素和整体记录：

- `hausdorff`：输出与参考在两个方向上的最大距离（计划的单位），以及出现该距离的元素；`max_deviation` 只计输出顶点；
- 闭合子路径的 `area_error_ratio` 和 `length_error_ratio`；
- `topology_changes` 及每项说明：环塌缩、方向翻转、出现参考中没有的自交、子路径丢失或增加；
- `raster_iou`：闭合输出与参考在 `raster_pitch` 网格上（nonzero）填充后的 IoU；对 `raster.resvg` 是与参考渲染的 IoU；
- 非有限坐标数 `non_finite`，以及参考能分辨的最小距离 `resolution`。

未测量的值为 `null`，不是 0。每行按 `acceptance` 判为 `pass`、`fail` 或 `unknown`，并列出未满足的限制；只有每个元素都满足时才通过，一个差的元素不会被平均掉。

## 成本 {#cost}

| 计数器 | 含义 |
|---|---|
| `points_in`、`segments_in`、`points_out`、`segments_out`、`bytes_in`、`bytes_out`、`pixels` | 输入与输出的量 |
| `ops` | 按种类的抽象指令数（add、mul、div、sqrt、trig、cmp、conv、store），每个记为 1（`docsvg-abstract-ops-1`） |
| `allocations`、`allocated_bytes` | twin 中 Vec 的增长 |

插桩 twin 是 kernel 运算的逐表达式副本，边算边计数。它在每一行与 kernel 一同运行，并逐位比较两者的输出；`twin_verified` 表示是否一致，只有一致时才报告计数。`io_only` 的 kernel 只统计输入和输出。成本按元素统计（`per_element`，`attribution: exact`）；渲染器处理整张图纸（`whole_document`）。

## front {#fronts}

对每个 family 和用例，front 是在质量和成本上都不被其他行同时超越的行（默认为 Hausdorff 对抽象指令数；压缩对字节数，渲染的 IoU 损失对像素数）。所有用例的 front 对每个参数点的成本求和，并取最差的质量。`recommended` 是通过 acceptance 的最便宜的行。`pareto.svg` 为每个 front 绘制按合格与否着色的点（`data-row` 指明行）以及连接 front 的线。

同一计划和同一构建得到逐字节相同的 `report.json` 和 `pareto.svg`。`digest` 是把 digest 置空后写出的报告的 SHA-256；写出后被修改的报告在读取时会被拒绝。

## 外部测量 {#external}

trace 是 JSON Lines。第一行是头部，其余每行是报告中某一行的一个样本：

```json
{"record":"header","format":"document-svg/kernel-trace","version":"1.0","kind":"measured","kernel":"flatten.adaptive","kernel_version":"1","build_id":"fw-2f9c","target":{"cpu":"cortex-m4","isa":"thumbv7em","compiler":"rustc 1.90","flags":"-C opt-level=3"},"clock":{"id":"dwt-cyccnt","hz":168000000},"instrument":"DWT CYCCNT","code_size_bytes":1184,"metrics":[{"name":"cycles","unit":"cycles"}]}
{"record":"sample","case":"dense","case_sha256":"90c5…","parameters":{"tolerance":0.02},"iteration":1,"warmup":false,"status":"ok","values":{"cycles":41120}}
```

`kind` 为 `measured`（硬件）、`virtual`（模拟器或虚拟 MCU）或 `static_estimate`（静态分析），三者分集合保存，从不混成一个数。静态估计要写明 `tool`、版本、`cpu_model` 以及 `model_supported`；没有对应模型的 CPU 记为 `unsupported` 并附原因，不用其他 CPU 的模型代替。指标单位为 `cycles`、`instructions`、`ns`、`us`、`ms` 或 `bytes`，按原样保存。

每行按迭代顺序保留所有成功的样本，给出最小值、中位数、p90、最大值和中位数绝对偏差，按位置列出离群值，并统计预热、失败和超时。样本少于 `min_samples` 的行为 `insufficient`，没有样本的为 `failed`。若该行的成本是按元素统计的，则按各元素所占的计数工作量拆分整次调用的测量值，作为估计给出，附带由测量最小值和最大值得出的 `low`、`high`，以及未分摊部分的说明。

harness 的做法示例：为目标构建 kernel，用周期计数器（如 DWT CYCCNT）或 `perf stat` 运行报告中每一行的用例和参数，每次迭代写一个样本；或以目标的 `-mcpu` 对 kernel 的循环运行 `llvm-mca` 并写出其估计。这些在此都没有运行或验证：fixture 中的 trace 是为测试导入而虚构的数值。

## 比较 kernel {#compare}

`compare` 接收基准报告和候选报告（可以是同一个文件）以及各自的 kernel。参数相同的 kernel 逐行配对；同一 family 的不同 kernel 在相同质量下比较：对基准的每一行，选取质量指标不差且拓扑变化不多的最便宜候选行。每对的判定如下：

| 判定 | 含义 |
|---|---|
| `improved` | 质量不降而更便宜 |
| `unchanged`、`costlier` | 质量相同，成本相同或更高 |
| `lower_quality`、`faster_but_lower_quality` | 无论节省了什么，某项质量更差 |
| `fails_acceptance` | 未满足基准满足的限制 |
| `no_candidate_at_this_quality`、`unpaired` | 没有可与基准对比的候选行 |

只有没有任何降低质量或增加成本的判定时才是 `accepted`；全部不变时为 `no_change`；否则为 `rejected`。一对的外部数值只有在种类、目标、时钟、工具和测量仪器都相同且双方都为 `ok` 时才排序；否则 `comparable` 为 false 并说明原因，代码大小并列显示。

## 拒绝 {#refusals}

| 代码 | 含义 |
|---|---|
| `invalid_plan`、`invalid_trace`、`invalid_report` | 不是此格式的文档、id 重复、值越界，或报告写出后被修改 |
| `stale_case` | SVG 与计划的 `sha256` 不是同一版本 |
| `unit_mismatch`、`unit_undeclared`、`unsupported_unit` | 其他单位的长度或指标、图纸声明的尺寸与计划的比例不符，或完全没有尺寸 |
| `unknown_kernel`、`kernel_version_mismatch`、`build_mismatch` | 此 docsvg（或报告）中没有的 kernel、版本或构建；其他构建的 trace 不会混入报告 |
| `unknown_parameter`、`missing_parameter`、`unknown_element`、`unknown_case`、`parameters_mismatch` | 与 kernel、图纸或报告的行不匹配的名称 |
| `case_revision_mismatch`、`plan_mismatch`、`reference_mismatch`、`counter_model_mismatch`、`family_mismatch`、`no_common_case` | 两侧不是在相同的输入、参考或计数模型上运行的 |
| `conflicting_duplicate` | 同一次迭代以不同内容出现两次 |

AI 代理可通过 `docsvg mcp` 的只读工具 `kernel_eval` 使用 `run`、`compare` 和 `import`；它只返回结果，不写任何文件。

## 注意事项 {#pitfalls}

> [!WARNING]
> 抽象指令数不是周期数。计数相同的两个 kernel 在真实 CPU 上的速度可能相差很大；要了解这一点请导入测量值，并只在同一目标上比较。

> [!WARNING]
> 参考能分辨的偏差下限是 `reference.flatten_tolerance`。设置得比它更细的 kernel 会显得完美；请让参考比扫描的任何值细一个数量级。

> [!WARNING]
> `raster.resvg` 渲染整张图纸（包括描边），而其他 kernel 按所选元素的填充判定；栅格用例请使用填充图形。

> [!WARNING]
> trace 按原样接受：docsvg 检查它是否与报告相符（kernel、版本、构建、用例版本、参数、单位），但无法判断数值是否真实。

## 相关页面 {#related}

- [加工](fabrication.md)：`flatten.adaptive` 背后的 SVG 读取与分段。
- [工作计划](work-plans.md)：`flatten.work_ir` 背后的工作 IR。
- [仿真测试](simtest.md)：由图纸进行的虚拟时间运行与 trace。
- [功能对照](capabilities.md)：各运行时提供的功能。
