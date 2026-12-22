# 试验失败假设

`docsvg failure` 接收模型对录制的机器人运行为何失败的假设，在仿真中逐一试验，并把能复现失败的假设与同一秒的录制画面并排。

看过失败运行的模型可以猜测出了什么问题：货架靠得更近、编码器不再响应、地面潮湿。这些只是猜测。在这里，每个猜测都要指明[反例规格](counterexample.md)中的一个变量，然后改变该变量并运行。规格中没有对应变量的条件保留为 `inexpressible`（无法表达）。报告说明什么能复现失败，从不说明原因。docsvg 不调用模型，不发送任何内容，也不向机器人下达指令。

## 开始之前 {#before}

- 场景的[反例规格](counterexample.md)。未改变的场景必须通过录制运行未满足的那些期望。
- 模型看过的帧，即 [`docsvg robotlog read`](robotlog.md) 写出的文件夹。

```bash
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 9 --end 13 --fps 4 --output reads/1
```

若是普通视频，请用其他工具取出帧，并在同一文件夹中放入 `frames.json`：

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 11.0, "file": "f44.png"}]}
```

## 告诉模型可以指明什么 {#context}

```bash
docsvg failure context aisle.json --read reads/1 --output context.json
```

`context.json` 包含指示、各变量及其单位、基准值和范围、期望、仿真未涵盖的内容、各帧的秒数，以及 `answer_schema`。该模式只接受此规格中的变量和期望。如有同一图纸的[固件跟踪](firmware-trace.md)，可用 `--trace index.json` 加入其操作。把帧、图纸和此文件交给模型。

回答中的每个假设对应一个条件：

```json
{"id": "dropout", "text": "The encoder stopped answering.",
 "variable": "x-dropout", "value": 5,
 "evidence": [{"frame_seconds": 11.0, "trace_id": null, "text": "It stands still."}],
 "confidence": null}
```

条件没有对应变量时，`variable` 和 `value` 都为 null。只是无法判断数值时，仅 `value` 为 null，此时试验规格中的取值。

## 试验假设 {#test}

```bash
docsvg failure test aisle.json --hypotheses answer.json --read reads/1 \
  --start 9.4 --map maps/aisle --output report
```

```text
reproduced dropout (failure_reproduced): at x-dropout = 5 samples the run fails reaches-goal and never-stops
  reaches-goal fails at 3 samples and holds at 2
  never-stops fails at 3 samples and holds at 2
  14 pair(s) of frames: report/hypotheses/dropout/comparison/side-by-side.svg
inexpressible slip (no_variable): no variable of the specification stands for this condition
not_reproduced gap (failure_absent): none of the 5 value(s) of aisle-gap tried makes the run fail reaches-goal and never-stops
1 reproduced, 1 not, 1 inexpressible, 0 untested. A reproduction is not the cause; a person decides.
```

| 结果 | 含义 |
|---|---|
| `reproduced` | 只改变该变量时，有一次运行未满足录制中未满足的全部期望 |
| `not_reproduced` | 有运行得到判定，但都未复现。只有部分期望失败时为 `failure_partly` |
| `inexpressible` | `no_variable`、`unknown_variable`、`outside_range`、`not_integer` 或 `base_value`。没有运行，也不会把数值移到范围内 |
| `untested` | 没有用例能得到判定，例如全部违反摆放约束 |

数值会连同其两侧各至多两个值一起试验，间隔为范围的二十分之一，且不会越过基准值。报告会说明每项期望在哪两个值之间开始失败。`--expectation ID` 用您的判断代替模型对未满足期望的判断。

如果回答针对另一份规格或录制、指明了契约中没有的期望，或未改变的场景本身就失败，则在运行之前以退出码 3 拒绝。

## 与录制对照 {#compare}

每个已复现的假设都有一个 `comparison` 文件夹。`side-by-side.svg` 左侧为录制帧，右侧为同一秒的仿真帧，最多 24 对，取最接近失败时刻的。`scene.svg` 和 `motion.json` 是作为[动效视频](video-read.md)的仿真运行。

| 选项 | 增加的内容 |
|---|---|
| `--start 秒` | 运行开始时在录制中的秒数。报告会说明录制的失败晚了或早了多少。不指定时，把两次失败的时刻对齐 |
| `--map DIR` | [`docsvg spatial map`](spatial.md) 为此图纸写出的文件夹。每对画面会附上录制位置与仿真位置之间的距离 |

可以把这些成对画面交给模型，询问有何差异。回答会与测得的距离一起保存，等待人工审核：

```bash
docsvg failure schema --differences > differences.schema.json
docsvg failure differences report --differences differences.json --output gaps.json
```

针对不存在的画面对的差异会附上原因并剔除，退出码为 1。

## 阅读报告 {#report}

| 文件 | 内容 |
|---|---|
| `report.json`、`report.md` | 每个假设的结果、证据、用例和对照 |
| `overlay.svg` | 图纸上叠加的仿真路径，使用 `--map` 时还有录制路径 |
| `annotations.json` | 每个假设对应一条待审核的[标注](annotations.md)。多个模型的假设可用 [`docsvg annotate compare`](model-comparison.md) 对照 |
| `hypotheses/ID/dataset/` | 由假设生成的规格及其运行，可用 `docsvg counterexample replay` 再次核对 |
| `frames/` | 被引用或对照的录制帧 |

证据会重新查找：`not_shown` 表示返回的帧中没有该秒，`not_in_trace` 表示索引中没有该条目。假设仍会被试验。模式为 `schemas/failure-*-1.0.schema.json`。

## 在 Rust 中使用 {#api}

```rust
use document_svg::failure::{Outcome, Recording, Setting, test};

let recording = Recording::open(&["reads/1"], None)?;
let examination = test(&Setting { spec: &spec, recording: &recording, /* … */ }, &answer)?;
for one in &examination.report.hypotheses {
    println!("{}: {}", one.id, one.outcome.name());
}
```

`Setting` 也可以接受其他 `SimAdapter`。没有对应的 MCP 工具。

## 尚未验证的内容 {#unverified}

以上用合成的失败和编造的回答检查，没有使用真实的录制、机器人或模型：

- 模型能否根据录制指明正确的变量。
- 相机画面与图纸外观差别很大时，并排画面是否有帮助。
- 内置运动学适配器以外的适配器。该适配器不涉及接触、摩擦和载荷。

## 注意事项 {#pitfalls}

> [!WARNING]
> **复现不等于原因。** 传感器缺失和车轮卡住都可能让机器人停在同一处。在做任何改动之前，请先寻找能区分两者的线索。

> [!WARNING]
> **未复现不等于排除。** 只是在省略了许多因素的模型上试了几个值。

> [!WARNING]
> **对齐失败时刻会掩盖时间差。** 知道运行何时开始时，请指定 `--start`。

> [!WARNING]
> **`inexpressible` 说明规格有缺口。** 如果多个假设都指向同一个缺少的条件，请为它添加变量，或使用能处理它的仿真器。

## 相关页面 {#related}

- [由图纸生成反例](counterexample.md)：变量和运行。
- [把机器人录制放到平面图上](robotlog.md)：帧和位置。
- [多个模型标注的比对](model-comparison.md)：并排查看多个模型的假设。
- [命令行](cli.md)：所有 `docsvg` 命令。
