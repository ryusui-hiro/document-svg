# 由图纸生成仿真测试

`docsvg simtest` 把 SVG 中画出的区域、禁入区、目标和路径变成面向虚拟 MCU 与物理模型的测试契约，在运行前拒绝与仿真器不匹配的契约，并以 pass、fail 或 unknown 判定运行结果，附带能回到图纸元素的证据。

契约分别保存每个条件的来源（SVG 元素 id 与图纸版本）、长度所用的坐标系、场景（模型、固件、初始状态、传感器通道和事件）、期望，以及哪个仿真器可以用什么种子、时间步长和上限运行它。运行本身是虚拟时间中所发生事情的轨迹；结果是供人、查看器或 CI 读取的另一份记录。本仓库提供契约、检查、判定器和一个内置的伪适配器，不提供虚拟 MCU 或物理引擎。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或仓库的检出。见[安装](installation.md)。
- 一个 SVG，其中每个条件都画成带有自己 `id` 的图形：区域和禁入区为闭合图形，目标为圆或闭合图形，路径为线。根元素须以 `mm`、`cm` 或 `in` 声明尺寸，否则需给出比例。
- `docsvg simtest schema` 输出 JSON Schema，与仓库中的 [`schemas/simtest-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/simtest-1.0.schema.json) 相同，描述契约、轨迹的一行、结果和适配器的能力声明。

## 绑定、检查、运行 {#quick}

<!-- tabs -->
### 命令行

```bash
# 从条件所指的元素读取几何形状，并记录图纸版本
docsvg simtest bind draft.json --svg cell.svg --output contract.json

# 运行前拒绝：单位、坐标系、标定、已改动的图纸、不支持的输入
docsvg simtest check contract.json --svg cell.svg

# 用内置运动学适配器运行并判定：trace.jsonl、result.json、overlay.svg
docsvg simtest run contract.json --svg cell.svg --output out

# 判定其他运行器记录的轨迹
docsvg simtest evaluate contract.json runner/trace.jsonl --svg cell.svg --output judged
```

### Rust

```rust
use document_svg::simtest::{bind, parse_contract, simulate, BindOptions, KinematicAdapter};

let svg = std::fs::read("cell.svg")?;
let draft = parse_contract(&std::fs::read_to_string("draft.json")?).map_err(|r| r.to_string())?;
let contract = bind(&draft, &svg, &BindOptions::default()).map_err(|r| format!("{r:?}"))?;
let (trace, result) = simulate(&contract, &KinematicAdapter::new(), Some(&svg));
println!("{} pass, {} fail, {} unknown", result.summary.pass, result.summary.fail, result.summary.unknown);
```
<!-- /tabs -->

对缺测的示例运行 `run`，会为每个期望输出一行并给出计数：

```text
Run run-a03f029c6a2f9a56: complete at 6 s virtual time (300 steps), drawing checked
pass    stops-after-dropout: the controller was in state stopped 0 s after drop (virtual time)
pass    stops-in-gap: entered sensor-gap at 1.36 s
pass    clear-of-keep-out: kept clear of keep-out for the whole run
pass    inside-cell: stayed within cell at every boundary
pass    never-arrives: the controller was never in state arrived
5 pass, 0 fail, 0 unknown
```

运行完整且所有期望通过时退出码为 0；有 fail 或 unknown、或运行为 partial 时为 1；契约在运行前被拒绝时为 3。仓库自带的示例在 `tests/fixtures/simtest/`：`cell.svg` 和三份草稿，`normal.json`、`dropout.json`（在传感器缺口中位置读数缺失一次，之后固件必须停止）和 `delayed.json`（位置读数晚到 0.1 秒，严格的 `follow` 会发现它）。

## 契约 {#contract}

| 部分 | 内容 |
|---|---|
| `source` | 图纸文件名、文档版本（SVG 字节的 `sha256`）和显示版本（`rendition`，即以此转换器版本和默认选项绘制图纸时的 SDK rendition id），由 `bind` 写入 |
| `frame` | `id`、`unit`（`mm`、`cm`、`m`、`in`）、`y_axis`（与 SVG 相同的 `down`，或镜像的 `up`）、`scale`（每个 SVG 用户单位对应的坐标系单位）与 `scale_status`（图纸 `declared` 或 `specified`），以及条件所假定的 `calibration`（`id`、`version`） |
| `conditions` | `region`、`keep_out`、`target` 和 `path`，各自带 `source.element_id`、以坐标系单位表示的 `geometry`、在图纸 source 空间中表示同一形状的 SDK `selector`，以及可选的 `tolerance` |
| `channels` | 传感器（以及仅声明的执行器）通道：`quantity`（`position_x`、`position_y`、`heading`）、`unit`、`range`、`interface`（如 `encoder0`）、`direction` 和带种子的 `noise` |
| `scenario` | `model`（`point` 或 `differential_drive`，其版本和上限）、`controller`（种类、固件名与 build、要跟随的路径、速度、读取的传感器、看门狗）、`initial` 状态和 `events` |
| `expectations` | `reach`、`avoid`、`stay_within`、`enter`、`follow` 和 `state`，各带一个 `id` |
| `simulator` | 允许运行它的适配器及其版本；伪适配器注入的 `faults` |
| `run` | `seed`、虚拟 `clock`（`step`、`max_lag`）、`limits`（`duration`、`max_steps`）和默认 `tolerance` |

`bind` 使用与[制作](fabrication.md)相同的 SVG 读取器读取图形，并应用所有变换。区域和禁入区的元素必须闭合，目标取圆心或闭合图形的形心，每个元素必须是一条子路径：id 不存在、需要闭合却是开放的、或由多条子路径组成时，一律拒绝而不猜测。SDK selector 可在图纸的 manifest（`docsvg manifest cell.svg`）上解析，其页面把 SVG 用户空间记录为 source 空间，因此[标注工具](annotations.md)可以显示相同位置。

## 事件、触发器和读数 {#events}

一个事件由一个触发器和一个或多个动作组成。触发器只在虚拟时间的同步边界（每 `run.clock.step` 秒）上检查：

| 触发器 | 触发于 |
|---|---|
| `at` | `time` 当时或之后的第一个边界 |
| `enter`、`exit` | 模型在区域外之后首次位于区域内（边缘算在内）的边界，或相反 |
| `after` | 另一事件之后 `delay` 秒或更久的第一个边界 |

同一边界上到期的事件按 `priority` 升序、再按契约中列出的顺序应用；同一边界上由另一事件引发的 `after` 事件排在其后。从不使用主机接收任何内容的顺序。动作有 `set_sensor`（在 `samples` 个边界内替换读数）、`delay_response`（让传感器读数晚 `delay` 秒送达）和 `observe`（记录一个带标签的时刻）。读数写作 `{"value": 12.5, "unit": "mm"}` 或 `{"missing": true}`；0 从不代表缺测，单位与通道不同或超出通道范围的值会被拒绝。

## 运行前拒绝 {#refusals}

`docsvg simtest check`、`run` 和 `preflight` 函数在以下情况下拒绝契约，不运行任何东西：

| 代码 | 含义 |
|---|---|
| `unbound`、`invalid_contract` | 没有几何的条件、重复的 id、引用不存在的条件、通道或事件、超出范围的数值 |
| `unit_mismatch` | 坐标系、通道或读数的单位不被适配器接受，或位置通道不使用坐标系单位；长度从不换算 |
| `frame_mismatch`、`calibration_mismatch` | +y 方向、坐标系 id 或标定版本与适配器（判定时为轨迹）不同 |
| `stale_document`、`stale_display`、`stale_geometry` | 给出 `--svg` 时：图纸是另一个版本、在此构建中显示不同、或某元素现在读出的形状不同；请重新绑定并复查条件 |
| `unsupported_adapter`、`unsupported_model`、`unsupported_controller`、`unsupported_channel`、`unsupported_trigger`、`unsupported_action`、`unsupported_clock`、`unsupported_capability` | 适配器未声明，例如接口 `can0`、执行器、主机时钟或故障注入 |
| `out_of_range` | 超出通道范围的读数，比适配器允许更短的步长或更长的上限 |

`docsvg simtest adapters` 输出内置适配器的声明：模型、控制器、单位、坐标轴、通道及其单位与接口、触发器、动作、时钟、步长与上限，以及是否确定性。

## 运行与轨迹 {#run}

由一个协调器推进虚拟时间。在每个边界上，它先应用到期事件，读取被控对象的传感器（依次加入带种子的噪声、延迟和替换），让控制器（虚拟 MCU 一侧）处理读数并推进到下一个边界，再让被控对象（物理一侧）应用指令并推进。只有双方都确认该边界后才进入下一个边界。若某一参与者停止、超时或报告的时钟落后超过 `max_lag`，运行以 `partial` 结束，并留下指名该参与者的故障记录；只有一侧推进的运行从不报告为完整。在场景时长之前达到 `max_steps` 同样是 partial。

轨迹是 JSON Lines。第一行是头部（`run_id`、契约的 id 和 SHA-256、种子、时钟、含标定的坐标系、适配器及其参与者）；其余每行是 `sample`（真实位姿、控制器看到的读数、其状态和指令）、`event`、`fault` 或 `end`，并带有 `run_id`、`stream`、`epoch`、`sequence`、`step` 和 `t`。判定轨迹时，记录按 `epoch` 和 `sequence` 排序而不是按行序；只使用最后一个 epoch（更早的是重启前的运行）；完全相同的重复被丢弃并计数；同一 sequence 内容不同、含有 schema 中没有的字段（如主机时间）、或 `t` 不是其 step 的虚拟时间的记录会被拒绝。

## 结果与叠加图 {#result}

`result.json` 为每个期望给出判定：

- `pass` 或 `fail`，附带时刻（step、时间、sequence、位置）、测得的距离或延迟及其单位、相关事件，以及 `sources`：条件、SVG 的 `element_id` 和 SDK selector。
- 轨迹无法确定时为 `unknown`，典型情况是运行为 partial：在故障之前未进入禁入区并不等于 pass。

结果还记录运行状态与原因、种子、适配器、轨迹的 SHA-256、事件的触发时刻与位置、故障、轨迹的重新排序情况，以及 `measurement`：时钟为虚拟时钟，`host_time` 和 `hardware` 为 false。以虚拟时间测得的延迟不是硬件上的最坏执行时间。`reproducibility` 说明重放需要什么（相同的契约、种子、适配器版本和 docsvg 构建）及其限制：point 模型只使用精确舍入的运算，differential_drive 模型使用平台的 `sin`、`cos` 和 `atan2`。

给出 `--svg` 时，`overlay.svg` 原样嵌入图纸，并在其上的 `docsvg-simtest` 图层中绘制：以最差判定的颜色勾勒每个条件、模型走过的路径、每个事件触发的位置以及每个判定的证据点，分别带有 `data-condition`、`data-element-id`、`data-assertion` 或 `data-event`。

## 适配器 {#adapters}

`SimAdapter` 声明 `Capabilities`，并为一份契约准备两个参与者：`Controller`（固件：输入读数、输出指令、推进到某一虚拟时间）和 `Plant`（输入指令、推进、输出位姿）。内置的 `KinematicAdapter` 是伪实现：一个在缺失 `watchdog_samples` 次读数后停止的路点跟随控制器，以及 point 或 differential-drive 运动学模型，并可注入 `stop`、`timeout` 和 `lag` 故障，用于测试未完成运行的记录方式。

Renode 这类虚拟 MCU 的适配器将通过其 External Control API 实现 `Controller`（把每个通道的读数写入 `interface` 所指的外设，把机器推进到边界，再读回执行器），物理引擎的适配器则实现 `Plant`。两者都不在此提供，也未经验证：本仓库测试的是契约、协调器的顺序和检查。AI 代理可通过 `docsvg mcp` 的只读工具 `simtest` 使用 `check`、`run` 和 `evaluate`。

## 注意事项 {#pitfalls}

> [!WARNING]
> 内置运动学适配器不是对你的机器的仿真。pass 只说明契约、条件和判定彼此吻合，不说明固件时序或物理。

> [!WARNING]
> 以 `px`、`pt` 或无单位绘制的图纸没有物理尺寸。请给 `bind` 加上 `--scale`；尺寸从不猜测，图纸改动后契约在重新绑定之前视为过期。

> [!WARNING]
> 虚拟时间既不是主机时间也不是硬件时间。硬件上的测量请作为另一种结果保存；含主机时间的轨迹会被拒绝。

> [!WARNING]
> 每个元素需要自己的 `id`，且只有一条子路径。分组或合并的路径会被拒绝，而不是靠猜测拆分。

## 相关页面 {#related}

- [制作](fabrication.md)：相同的 SVG 读取器、单位与比例规则。
- [锚点与标注](annotations.md)：已转换图纸上的 manifest、selector 和坐标空间。
- [用于 AI 提示词的 SVG](ai.md)：MCP 服务器及其他工具。
- [功能一览](capabilities.md)：各运行环境能做什么。
