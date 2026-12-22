# 作业计划：从 SVG 到绘制与拍摄

`docsvg work` 把 SVG 的线条、图形和曲线变成一台已校准的双轴机器（笔式绘图仪、绘图机器人，或在各点拍照的相机平台）的作业计划。在写出任何内容之前，它会对照机器当前的状态检查计划。之后可以模拟计划、写成 G-code，并在不重复任何操作的前提下恢复一次运行。

计划（MotionRecipe）有三种操作：`tracePath`（落笔沿路径描画）、`moveWithoutDrawing`（抬笔移动）和 `captureAtPoint`（拍摄）。每个操作都记录它来自的 SVG 元素和分段、工具状态、速度上限、前置与后置条件，以及输入的摘要。计划是[检查配方](inspection-recipes.md)的物理作业载荷，而不是另一套工作流：作业可以写明配方、它的版本和它的运行。

## 开始之前 {#before}

- 已安装 docsvg。参见[安装](installation.md)。
- 由直线、矩形、圆、椭圆、折线、多边形和路径组成的 SVG。文本和图片会被拒绝（若指定，则作为跳过项列出）；请先把文本转换为路径。
- 机器配置（JSON）：机器的单位、轴的范围、速度和加速度、工具，以及在机器上测得的工作面校准。
- 作业（JSON）：工作面、图纸在其上的位置、笔、展平容差和顺序。
- 不需要机器：模拟适配器可以代替它。

## 计划、检查、模拟与 G-code {#quick}

```bash
docsvg work validate --job job.json --profile plotter.json
docsvg work plan drawing.svg --job job.json --profile plotter.json --output plan.json
docsvg work check plan.json --profile plotter.json --svg drawing.svg --adapter gcode
docsvg work simulate plan.json --profile plotter.json --svg drawing.svg \
  --run run.json --journal machine.json --trace trace.json --overlay overlay.svg
docsvg work gcode plan.json --profile plotter.json --svg drawing.svg --output plan.nc
```

`plan` 显示状态、数量、长度、最大展平误差，以及所有未纳入计划的内容：

```text
plan-9a80534512e4 planned
  17 operation(s): 7 trace(s) (4 closed), 9 move(s), 1 capture(s); 160 point(s)
  drawing 845.231338 mm, travel 558.056751 mm (662.510262 mm in drawing order); largest flattening deviation 0.047259 mm
  skipped svg-circle-9#0 (capture_marker): marks a capture point; photographed, not traced
  skipped svg-line-8#0 (duplicate): traces the same line as svg-line-1#0 within 0.05 mm
```

退出状态在 valid、planned、ready、completed 或 written 时为 0，在 invalid、blocked、refused、uncertain 或未完成时为 1，无法读取文件时为 2。`validate` 和 `plan` 加 `--json` 时输出 JSON；其他命令把记录写到你指定的文件中。

机器配置和作业的形式如下（完整示例见 `tests/fixtures/work/`）：

```json
{
  "schemaVersion": "1.0", "kind": "document-svg/machine-profile",
  "machineId": "plotter-a3", "revision": 3, "kinematics": "cartesian-2axis", "unit": "mm",
  "axes": {"x": {"min": 0, "max": 430, "maxSpeed": 200, "maxAcceleration": 1500},
           "y": {"min": 0, "max": 310, "maxSpeed": 150, "maxAcceleration": 1000}},
  "tools": [{"toolId": "pen-black", "kind": "pen", "drawSpeed": 40, "travelSpeed": 120, "settleMs": 150,
             "gcode": {"down": ["M3 S30", "G4 P0.15"], "up": ["M3 S90", "G4 P0.15"]}}],
  "calibration": {"revision": "cal-2026-12-01", "surfaceId": "desk-a3", "unit": "mm", "maxResidual": 0.2,
                  "points": [{"surface": [0, 0], "machine": [5, 302]},
                             {"surface": [400, 0], "machine": [405, 302]},
                             {"surface": [0, 280], "machine": [5, 22]}]}
}
```

```json
{
  "schemaVersion": "1.0", "kind": "document-svg/work-job",
  "confirmation": {"status": "confirmed"},
  "surface": {"surfaceId": "desk-a3", "unit": "mm", "width": 420, "height": 297},
  "placement": {"method": "declared", "origin": [20, 20]},
  "toolId": "pen-black",
  "flattening": {"tolerance": 0.05, "maxPointsPerOperation": 5000, "maxPoints": 100000},
  "order": "nearest",
  "expect": {"calibrationRevision": "cal-2026-12-01"}
}
```

AI 代理可以用 `docsvg mcp` 的 `plan_work` 工具做计划。它是只读的：只做计划和检查，既不发送也不写入。Rust 程序使用 `document_svg::work_ir`：

```rust
use std::path::Path;
use document_svg::work_ir::{self, ExecuteOptions, SimulationAdapter, WorkDocument};

let document = WorkDocument::open(Path::new("drawing.svg"), None)?;
let plan = work_ir::plan(&document, &job, &profile);
let mut machine = SimulationAdapter::new(&profile, &plan, None);
let report = work_ir::execute(&plan, &profile, None, &mut machine, &ExecuteOptions::default())?;
let trace = machine.trace(&report.run_id, &plan);
```

## 从 SVG 到机器 {#frames}

坐标经过三个坐标系，计划把每个矩阵保存在 `frames` 中：

1. **SVG 用户单位**（y 向下），已应用所有 `transform` 和根元素的 `viewBox`。
2. **工作面**（原点在左上角，y 向下，单位为作业的 `surface.unit`）。作业的 `placement` 决定图纸如何放上去：
   - `declared` 使用 SVG 根元素以 `mm`、`cm` 或 `in` 声明的尺寸。
   - `scale` 给出 `unitsPerUserUnit`、`origin` 和以度为单位的 `rotation`。
   - `points` 给出成对的实测点：两点拟合相似变换，三点及以上拟合仿射变换。残差超过 `maxResidual` 的拟合会被拒绝。
3. **机器**，通过配置中的 `calibration`：成对的工作面点和机器点，采用同样的拟合和残差检查。只有两点时，用 `machineYAxis`（默认 `up`）说明机器 y 轴的方向。

工作面、校准和配置的单位必须是同一个物理单位（`mm`、`cm`、`m` 或 `in`）。没有物理尺寸的 SVG（`px`、`pt` 或无单位）绝不会被当作毫米读取。`declared` 会以 `unit_not_physical` 被拒绝，请改为给出 `scale` 或实测的 `points`。

## 计划包含的内容 {#plan}

- **展平**。曲线在机器单位下展平，因此 `tolerance` 是物理距离。分段数由曲线二阶导数的上界决定。曲线与线段之间的最大距离会被实际测量，并按操作和在汇总中记录。需要超过 `maxPointsPerOperation` 个点的曲线，或超过 `maxPoints` 的计划，会被拒绝（`too_many_points`）：绝不会通过稀疏化来凑数。
- **闭合轮廓、重复与移动**。闭合图形或终点回到起点的路径，是 `closed: true` 的描画，`closure` 为 `explicit` 或 `coincident`。与另一条描画重复（不论方向）的描画，会带着 `duplicate` 和 `duplicateOf` 列在 `skipped` 中；要再画一次，请使用 `"duplicates": "keep"`。每次描画和拍摄之前都有一个 `moveWithoutDrawing`。
- **绘制顺序与作业顺序**。`ordering.drawOrder` 按文档顺序列出描画和拍摄。操作按作业顺序执行。使用 `"order": "nearest"` 时，作业顺序前往最近的下一个起点，并可能反转开放路径（`reversed: true`）。计划记录两种顺序的空行程长度。
- **ID**。`operationId` 由元素和分段导出，因此从计划到运行、日志、轨迹和 G-code 注释都保持不变。`source.elementId` 是 `docsvg manifest` 和[标注](annotations.md)工具使用的 ID（`svg-line-1`、`svg-poly-3`）。当元素索引中没有对应元素时（椭圆，以及索引划分方式不同的路径）会省略它；`svgId`、`tag` 和 `ordinal` 仍能指明元素。`inputDigest` 涵盖工具、速度、路径和条件。
- **拍摄**。作业的 `capture.elements`（元素 ID，或 `#` 加 SVG 的 id）会在每个元素外接框的中心变成使用相机工具的 `captureAtPoint`。标记图形不会被画出，而是作为 `capture_marker` 列出。

未纳入计划的内容都会带着原因列在 `skipped` 中：`duplicate`、`unsupported_element`、`not_rendered`（位于 `defs`、`clipPath`、`mask`、`symbol`、`marker` 或 `pattern` 中）、`hidden` 或 `degenerate`。

## 输出之前拒绝的内容 {#checks}

未通过检查的计划状态为 `blocked`（作业或配置格式错误时为 `invalid`），没有操作，每个问题对应一条原因：

| 代码 | 含义 |
|---|---|
| `unit_not_physical`、`unit_mismatch` | 尺寸为 px 或 pt，或工作面、校准和配置的单位不同 |
| `untransformable`、`calibration_residual` | 这些点无法求出变换，或残差超过 `maxResidual` |
| `calibration_missing`、`calibration_mismatch`、`stale_calibration` | 没有校准、校准属于另一个工作面，或不是作业期望的版本 |
| `stale_display`、`stale_source`、`machine_mismatch` | 显示中的图纸、源文件或机器与作业期望的不同 |
| `unsupported_tool`、`unsupported_kinematics`、`unsupported_element` | 配置或适配器缺少的工具、不是双轴直角坐标的机器，或文本、图片和 `use` |
| `out_of_range`、`capture_target_missing`、`too_many_points` | 目标超出工作面或轴的范围、拍摄找不到元素，或点太多 |

`check`、`simulate` 和 `gcode` 会用传入的配置再检查一次。机器、校准、配置版本或单位发生变化，显示版本与 `--display-revision` 传入的不同，适配器无法驱动某个工具，或目标超出范围时，命令会在写出任何内容之前停止。`draft` 作业只在模拟中运行，除非指定 `--allow-draft`。`deprecated` 作业不会运行。

## 运行、恢复与不确定的操作 {#runs}

运行由 `runId` 标识，默认由计划和适配器导出。运行中的每个操作处于 `pending`、`sent`、`completed`、`uncertain` 或 `failed` 之一。发送以运行 ID、操作 ID 和输入摘要为键：

- 已完成的操作绝不会再次发送。再次运行同一命令只发送剩余部分（`--max-operations` 用于有意提前停止）。
- 相同的运行和操作 ID 但摘要不同即为冲突（`run_conflict`），可从运行记录中发现，没有记录时则从机器日志中发现。
- 结果丢失的操作变为 `uncertain`。运行被阻止，在 `docsvg work reconcile` 根据机器日志（`--journal`）或观察（`--evidence`）确认之前，`simulate` 和 `gcode` 都会拒绝（`uncertain_operations`）。不确定的操作绝不会自动重发，也绝不会自动视为完成。
- G-code 程序无法回报结果，因此写出的内容全部为 `sent`。在写出剩余部分之前，请先核对控制器报告已执行的内容。

## 模拟与叠加图 {#simulate}

模拟适配器是一台双轴机器，具有各轴的速度和加速度上限，以梯形速度运动。它像控制器一样保存日志（`--journal`）。`--lose-result OP` 和 `--drop OP` 可以模拟应答丢失和发送丢失。

轨迹以带时间的机器坐标和页面 pt 记录每个操作，并附上元素 ID 和分段。`compare` 测量描画路径与 SVG 精确几何的偏差（轨迹中的 `comparisons`）。叠加图在页面上用蓝色画描画、灰色虚线画移动、橙色画拍摄、红色画不确定的操作。每个标记都带有 `data-operation-id`、`data-element-id` 和 `data-segment`。恢复的运行会追加到同一运行的轨迹中。

## 由配置生成的 G-code {#gcode}

`docsvg work gcode` 按机器配置写出程序：

- 单位按配置为 `G21` 或 `G20`；
- 进给 `F` 取自操作的速度；
- 落笔和抬笔使用工具的 `down` 和 `up` 行，相机使用 `capture` 行；
- 程序以配置的 `start` 行开始，以 `end` 行结束；
- 每个操作前有一条 `(op …)` 注释，写明 ID、来源和摘要。

缺少所需行的工具会被拒绝，而不会凭空编造。

`docsvg reverse --format gcode` 是原有的固定导出：它总是把 SVG 用户单位写成毫米，进给和 `M03 S1000`/`M05` 固定，不了解校准、工具和运行。它没有改变，G-code 读取器及其测试数据也没有改变。

## 注意事项 {#pitfalls}

> [!WARNING]
> **只经过模拟，未在机器上验证。** 计划依据配置和模拟进行检查；实际控制器会自行规划加速度，结果可能不同。请先在工作面上方不落笔试运行一次。

> [!WARNING]
> **校准是一次测量。** 工作面或机器移动后，请重新测量，并为校准设置新的 `revision`。为旧版本做的计划随后会被拒绝，这正是预期的行为。

> [!WARNING]
> **描线，不填充。** 描画的是每个元素的中心线。线宽、填充、虚线、标记和文本都不会画出。

> [!WARNING]
> **椭圆和部分路径没有元素 ID。** 元素索引中没有椭圆的元素，也没有划分方式不同的路径的元素。这些操作改用 SVG 的 id、标签和位置来指明元素。

## 相关页面 {#related}

- [只重画漏掉的线](redraw.md)：把成品照片与计划比较。
- [检查配方](inspection-recipes.md): 以本计划为物理作业载荷的配方约定。
- [锚点与标注](annotations.md): 计划引用的元素 ID 和叠加图。
- [制作](fabrication.md): 以真实单位从 SVG 轮廓制作带通孔的板。
- [用于 AI 提示词的 SVG](ai.md#assistants): `docsvg mcp` 的工具，包括 `plan_work`。
- [功能一览](capabilities.md): 功能表中的 `work_plan`。
