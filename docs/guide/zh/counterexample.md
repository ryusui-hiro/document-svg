# 由图纸生成反例

`docsvg counterexample` 逐一改变 SVG 中所绘场景的条件（货架间距、物体位置、起始位姿、传感器缺失、噪声和延迟、速度），用[仿真测试契约](simtest.md)运行每个用例，并写出可复现的数据集，说明哪项改变使哪项期望失败；每个用例都绘回到图纸上。

规格把以下内容分开保存：基准场景（图纸、由它生成的 simtest 契约、数值所在的坐标系）、变体空间（少量声明式参数，不嵌入脚本）、生成的场景必须满足的约束、由模型或人提出的用例，以及缩小失败的搜索。数据集把无法生成的场景（`invalid`）、有意排除的场景（`excluded`）、中途停止的运行（`incomplete`）与通过或失败的运行分开记录。这里只运行 `docsvg simtest` 的伪运动学适配器，不连接物理引擎、机器人策略或机器人。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或本仓库的检出。参见[安装](installation.md)。
- 一张图纸和由它生成的 `docsvg simtest` 契约（草稿会在过程中绑定，已绑定的契约会与图纸核对）。参见[由图纸生成仿真测试](simtest.md)。
- `docsvg counterexample schema` 输出 JSON Schema，与仓库中的 [`schemas/counterexample-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/counterexample-1.0.schema.json) 相同，描述规格、用例、manifest 和 replay 报告。

## 检查、生成、replay {#quick}

<!-- tabs -->
### 命令行

```bash
# 生成前拒绝：单位、坐标系、标定、过时的图纸或契约、缺失的资源
docsvg counterexample check aisle.json

# 生成、运行并判定每个用例，缩小失败，写出数据集
docsvg counterexample generate aisle.json --output dataset

# 读回：核对所有哈希，重新生成每个契约，重新判定记录的轨迹
docsvg counterexample replay dataset --svg warehouse.svg

# 判定其他运行器写出的轨迹，每个用例一个 CASE-ID.jsonl
docsvg counterexample replay dataset --traces runner-traces
```

### Rust

```rust
use document_svg::counterexample::{generate, parse_spec, Inputs};
use document_svg::simtest::KinematicAdapter;

let spec = parse_spec(&std::fs::read_to_string("aisle.json")?).map_err(|r| r.to_string())?;
let inputs = Inputs {
    drawing: std::fs::read("warehouse.svg")?,
    contract: std::fs::read("warehouse.json")?,
    assets: Default::default(),
};
let dataset = generate(&spec, &inputs, &KinematicAdapter::new()).map_err(|r| format!("{r:?}"))?;
println!("{} cases, {} fail", dataset.manifest.summary.total, dataset.manifest.summary.fail);
```
<!-- /tabs -->

在仓库的 fixture（`tests/fixtures/counterexample/`：两个货架之间放着托盘的仓库通道，以及 `aisle.json`）上运行 `generate`，会输出计数，以及每个被证伪的期望对应的缩小用例和边界：

```text
20 cases: 9 pass, 9 fail, 2 invalid, 0 excluded, 0 incomplete (18 ran); 3 shrunk
falsified reaches-goal: 3 case(s) varying x-dropout, speed; minimal case-0020: x-dropout fails at 3 samples (holds at 2)
falsified clear-of-shelf-b: 4 case(s) varying aisle-gap, pallet-y; minimal case-0021: aisle-gap fails at 20 mm (holds at 20.5)
falsified clear-of-pallet: 2 case(s) varying pallet-y; minimal case-0022: pallet-y fails at 2 mm (holds at 1.75)
falsified never-stops: 2 case(s) varying x-dropout; minimal case-0020: x-dropout fails at 3 samples (holds at 2)
```

`generate` 写出数据集时退出状态为 0（找到失败用例正是目的），规格被拒绝时为 3；`replay` 全部一致时为 0，结果或判定不同时为 1，文件或图纸已改变时为 3。

## 规格 {#spec}

| 部分 | 内容 |
|---|---|
| `scene` | `drawing` 和基准 `contract` 的路径（相对于规格）及可选的 `sha256` 固定值，数值所在的 `frame`（`id`、`unit`、`y_axis`、`calibration`），用于无物理尺寸图纸的 `scale`，以及其他 `assets`（如机器人配置）的 id、路径和哈希 |
| `generator` | `strategy`（`one_at_a_time`、`grid` 或 `random`）、`seed`、random 的 `count`、`max_cases` |
| `parameters` | 要改变的内容，各有 `id`、`kind`、`range`、`levels` 或 `steps`、可选的 `resolution` 和取值的 `unit` |
| `constraints` | `inside`（条件位于区域内）和 `clear`（条件与另一条件至少相距 `min`）；违反的场景为 `invalid`，若 `"on_violation": "exclude"` 则为 `excluded` |
| `proposals` | 由模型（`ai`）或人（`person`）提出的用例及提出者；提出的值与采用的值分开保存 |
| `physics` | 要求的物理属性；simtest 适配器均不建模，因此 `required` 的属性会拒绝规格，可选的属性记为省略 |
| `search` | 是否缩小失败、`max_trials`、`max_steps` 以及针对哪些期望 |

| 种类 | 改变 | 单位 |
|---|---|---|
| `translate` | 沿 `axis` 移动区域、禁入区或目标 | 坐标系单位 |
| `gap` | 通过移动 `condition`，改变 `from` 与 `condition` 沿 `axis` 的间距（货架间距） | 坐标系单位 |
| `initial_offset` | 沿 `axis` 移动起始位置 | 坐标系单位 |
| `sensor_dropout` | 从 `at` 起 `channel` 的读数缺失该样本数 | `samples` |
| `sensor_noise` | `channel` 的噪声标准差 | 通道单位 |
| `sensor_delay` | 从 `at` 起 `channel` 的读数延迟该秒数 | `s` |
| `controller_speed` | 控制器的巡航速度 | 坐标系单位每秒 |
| `run_seed` | 运行的 seed | `1` |

每个用例都从基准用例出发：所有参数取基准值，契约与基准契约逐字节相同。取基准值的参数不改变任何内容。没有只改变外观的种类：每个参数都属于 geometry、sensing、timing 或 seed，用例会记录是哪一种。

## 生成前拒绝 {#refusals}

| 代码 | 含义 |
|---|---|
| `unit_mismatch`、`frame_mismatch`、`calibration_mismatch` | 规格的坐标系或参数的单位与基准契约不同；数值从不换算 |
| `stale_document`、`stale_display`、`stale_geometry`、`stale_contract`、`stale_asset` | 图纸、基准契约或资源不是固定或绑定的版本 |
| `missing_asset` | 规格指定的资源不存在；不会用默认值代替 |
| `unsupported_parameter`、`unsupported_property` | 生成器不改变的种类（如 `friction`）、被当作场景移动的路径、适配器不建模的必需物理属性 |
| `missing_condition`、`missing_channel`、`invalid_spec`、`too_many_cases` | 不匹配的引用、范围、水平和 id，以及超过 `max_cases` 的用例数 |

基准契约还必须通过适配器的预检，因此 [`docsvg simtest check`](simtest.md#refusals) 的所有拒绝都同样适用。

## 用例与结果 {#cases}

用例运行之前先检查其场景：约束；位于禁入区内的起始位置或 `reach` 目标（任务在构造上就不可能，所以场景为 `invalid`，而不是控制器失败）；超出范围或不是整数的提议值（保留为 `proposed`，不采用，也不截断到范围内）；以及适配器的预检。`cases.jsonl` 的每一行记录：

- `values`：每个参数的 `base`、`adopted` 和 `proposed` 值、单位和作用，以及是否 `varied`；`fixed` 列出保持基准值的参数；
- `changes`：与基准契约的每处差异，以 JSON Pointer 加 `from` 和 `to` 表示；`provenance`：每个参数作用的条件、通道或字段，以及 SVG 的 `element_id` 和 SDK selector；
- `expected`（`pass`：基准契约的所有期望都应成立）和 `status`：`pass`、`fail`、`invalid`、`excluded` 或 `incomplete`（中途停止或期望仍为 unknown），以及 `violations`；
- `run`：`origin` 为 `run`、运行 id、模型停止的位置和控制器状态、轨迹和结果的哈希；`assertions` 的判定及其指向的元素；`falsified`：该用例表明可能失败的期望。

`manifest.json` 对每个生成和提出的用例只计一次（`pass + fail + invalid + excluded + incomplete = total`），按期望也计数，未运行的用例记为 `not_run`；没有任何用例从分母中消失。缩小后的用例列在 `cases.jsonl` 中，但单独计数。manifest 还记录生成器（名称、版本、构建、策略、seed）、场景的哈希、环境（适配器及参与者、被测策略、物理模型建模和省略的内容、初始位姿、时钟、输出格式、资源，以及判定方式：按契约的期望在轨迹上判定，`visual_similarity` 为 false）、解析后的参数、证伪情况以及每个文件的 SHA-256。

## 搜索 {#search}

扫描之后，每个被证伪期望的第一个失败用例会向基准场景缩小：每个改变过的参数先恢复为基准值；如果失败随之消失，就在基准值与失败值之间按网格二分查找。缩小后的用例记录期望仍然失败的值（`failing`）和最近的未失败值（`passing`）、能够恢复的参数以及所用的运行次数。二分查找假定期望在两个值之间只改变一次；边界是在网格上找到的，未证明唯一。缩小到同一场景的两个期望共用一个用例。

## 叠加图 {#overlays}

`cases/CASE/overlay.svg` 是该用例契约和运行的 [simtest 叠加图](simtest.md#result)（原样嵌入的图纸、按用例位置以判定颜色绘制的条件、走过的路径、各期望的判定位置），上面加一层 `docsvg-counterexample`：每个被移动条件的基准轮廓和指向新位置的箭头（`data-base-of`、`data-element-id`、`data-parameter`）、被移动的起点、停止位置（`data-stop`、`data-final-state`），以及包含用例状态、取值和违规的标题。invalid 用例也会连同违规一起绘制。`overlay.svg` 是基准用例，加上每次运行按状态着色的停止位置，以及以文字表示的计数和边界。

## Replay 与新的运行 {#replay}

`replay` 不运行任何东西。它按 manifest 核对每个文件（`missing_file`、`stale_file`），按记录的版本核对图纸（`stale_document`），用 `base.contract.json` 和采用值重新生成每个用例的契约并比较哈希和差异，然后重新判定记录的轨迹（`origin` 为 `replay`，比较结果字节）；使用 `--traces` 时，判定其他运行器为该用例写出的轨迹（`origin` 为 `external`，比较判定）。改变策略或适配器后的新运行是带有自己 manifest 的新数据集。运动学适配器是确定性的；使用物理求解器或 GPU 的适配器可能无法给出逐位相同的轨迹，这一点未经验证。

## 注意事项 {#pitfalls}

> [!WARNING]
> 这里的通过或边界针对的是伪运动学适配器，它没有碰撞、打滑或质量。它只表明期望对哪个所绘条件敏感，不能作为机器人成功的证据。

> [!WARNING]
> 规格中的数值使用基准契约的坐标系。其他单位、坐标系或标定的规格会被拒绝；如需换算请自行完成并注明。

> [!WARNING]
> 模型的提议只是提议。超出参数范围的值保留为提议值，用例为 invalid；绝不会被截断成有效场景。

> [!WARNING]
> 计数包含 invalid、excluded 和 incomplete 用例。请引用完整摘要，而不只是已运行用例的通过率。

## 相关页面 {#related}

- [从图纸制作机器人用的带标签图像](labelled-images.md)：用于训练的场景、掩码和经过检查的图像。
- [试验失败假设](failure-hypotheses.md)：用这些变量试验模型对录制失败的猜测。
- [由图纸生成仿真测试](simtest.md)：判定每个用例所用的契约、适配器和期望。
- [从平面图到机器人地图](spatial.md)：标定的图纸、坐标系和单位。
- [用于 AI 提示词的 SVG](ai.md)：MCP 服务器的只读 `counterexample` 工具。
- [功能一览](capabilities.md)：各运行环境提供的功能。
