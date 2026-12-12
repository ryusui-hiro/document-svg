# 图纸元素与固件跟踪

`docsvg trace` 建立一个索引，把 SVG 图纸的元素、加工这些元素的机器的动作日志、以及同一次运行的固件指令跟踪联系起来：从线条上的一次停止可以找到对应的作业、当时运行的函数和地址；反过来，从函数或地址也能回到它为之运行的线条。

索引把“观测到的”和“只是时间相关的”分开保存。固件用作业 ID 标记了指令的对应是 confirmed；指令恰好在某个作业的时间窗口内运行的对应是 probable；符合多个作业的片段是 ambiguous，不会选择其中任何一个。每个对应都附带依据。索引说明的是同一次运行中哪些事情大约同时发生，而不是故障的原因。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或仓库的检出。参见[安装](installation.md)。
- 图纸，机器加工的每个元素都有 `id`，以及图纸的 document revision 和 display revision（由 `docsvg simtest bind` 记录；参见[仿真测试](simtest.md)）。
- 一次运行的已记录日志：针对这些元素 ID 的作业动作日志、每个核心一份指令跟踪，以及从固件 ELF 导出的符号表（例如用 `llvm-objdump` 或 `nm` 与 `addr2line`）。docsvg 只读取这些文件，从不运行固件、模拟器、调试器或反汇编器。
- `docsvg trace schema` 输出 JSON Schema，与仓库中的 [`schemas/fwtrace-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/fwtrace-1.0.schema.json) 相同。

## 为一次运行建立索引并查询 {#quick}

<!-- tabs -->
### 命令行

```bash
# 建立索引；图纸版本、运行、标定或构建不同时拒绝（退出码 3）
docsvg trace index stop/session.json --actions stop/actions.jsonl --instructions stop/cpu0.jsonl \
  --symbols symbols.json --svg plot.svg --output index.json

# 从图纸元素到作业、其事件和固件片段
docsvg trace query index.json --element stroke-b

# 从代码回到作业和元素
docsvg trace query index.json --function limit_switch_isr --build-id fw-xy-1.4.0+a1b2c3
docsvg trace query index.json --pc 0x80000304
docsvg trace query index.json --time 3.07..3.095

# 在图纸上画出某个函数为之运行的元素
docsvg trace overlay index.json --svg plot.svg --output overlay.svg --function limit_switch_isr
```

### Rust

```rust
use document_svg::fwtrace::{build_index, query_element, IndexSources, QueryOptions, TraceInput};

let (session, actions, trace) = (std::fs::read("session.json")?, std::fs::read("actions.jsonl")?, std::fs::read("cpu0.jsonl")?);
let (symbols, svg) = (std::fs::read("symbols.json")?, std::fs::read("plot.svg")?);
let index = build_index(&IndexSources {
    session: &session, actions: &actions,
    instructions: vec![TraceInput { stream: None, bytes: &trace }],
    symbols: Some(&symbols), svg: Some(&svg), cancel: None,
}).map_err(|refusals| format!("{refusals:?}"))?;
let answer = query_element(&index, "stroke-b", &QueryOptions::default());
for link in &answer.links {
    println!("{} {:?} {:?} {}", link.span_id, link.method, link.status, link.provenance.evidence);
}
```
<!-- /tabs -->

在仓库的停止 fixture 上（限位开关在第二条线的 60 % 处使其停止）：

```text
Run plot-stop (complete): 2 operations on 2 elements, 7 spans from 1 instruction stream, drawing checked
6 confirmed, 0 probable, 0 ambiguous links; 1 unresolved
```

`query --function limit_switch_isr` 通过作业 `op-2` 返回 `stroke-b`，附带 `path_at` 为 0.6 的停止事件，以及一个以 `exact_id`、`confirmed`、confidence 1 对应的片段。`query --element stroke-c` 返回 `empty`，原因是 `no_operations`：机器从未开始这条线，也不会拿时间相近的指令来替代。fixture 位于 `tests/fixtures/fwtrace/`：`normal/`、`stop/` 和 `skew/`（设备时钟快 100 s 并有漂移、没有作业标记、动作日志有缺失、有一段同步丢失、有重复行和乱序行）。

## 输入 {#inputs}

| 输入 | 内容 |
|---|---|
| 会话（`session.json`） | `run_id`；图纸的 `source`（`sha256`、`rendition`）和可选的 `scene_revision`；`robot`；`firmware`（`build_id`、可选的 `binary_sha256` 和 `symbols_sha256`、`isa`、`target`）；`geometry`（`frame_id`、`unit`、`transform` 引用和 `calibration`）；`clocks`；`streams`；`correlation` 窗口和 `limits` |
| 时钟 | 每个为 `simulation`、`device_monotonic` 或 `host_receive`。恰好有一个时钟没有 `sync`，即参考时钟。其他时钟按 `offset + t × (1 + drift_ppm × 10⁻⁶)` 在 ± `error` 秒内映射到它，`status` 为 `synced`、`estimated` 或 `unsynced`，并可有不映射的 `lost` 区间 |
| 动作日志（JSON Lines） | 头部给出运行、流、时钟、图纸版本、坐标系和标定；然后是 `operation`（`operation_id`、`element_id`、0 到 1 的 `path` 区间、`start`、`end`、`status` 为 `done`、`stopped`、`aborted` 或 `running`）、`event`（`kind`、`t`、`path_at`、可选的坐标系 `position`）以及表示缺失的 `gap` |
| 指令跟踪（JSON Lines） | 头部给出运行、流、核心、`build_id` 和时钟；然后是 `insn`（`pc`，可选 `opcode`、`t`、`cycle`、`instret`）、`marker`（`operation_id`，`edge` 为 `begin` 或 `end`）和 `gap` |
| 符号表 | `build_id`、二进制是否 `stripped`，以及按地址范围的函数、源代码行和内联范围 |

日志的每条记录都带 `epoch` 和 `sequence`。记录按 `epoch`、再按 `sequence` 排序，从不按主机接收的顺序：`host_t` 会保留但不用于排序。sequence 每条记录加一，缺号即为缺失；内容相同的重复会计数后丢弃，内容不同的重复则拒绝。sequence 只表示一个流内的顺序，不表示两个流之间的顺序；不同 epoch 的时间不做比较。

## 对应的建立方式 {#links}

每份指令跟踪被切分为片段（span）：在同一个函数、同一个作业上下文中、中间没有缺失的一串指令。片段保存其地址（最多 256 个不同地址，超出后保存范围）、函数和源代码行、sequence、周期和指令计数范围，以及时间：

- `measured`：每条指令都有时间；
- `anchored`：只被流中前后最近的带时间记录所夹住，不会为单条指令编造时间；
- `none`：两者都没有。

对应按以下顺序建立：

| 方法 | 状态 | 条件 |
|---|---|---|
| `exact_id` | `confirmed`，confidence 1 | 固件的 `marker` 把该片段放在这个 ID 的作业之内。`time_check` 说明片段时间是否与日志中的区间一致 |
| `time_window` | `probable`，0.8（需要用到时钟误差和窗口时为 0.6） | 片段在参考时钟上的 measured 时间恰好落在一个作业的区间内，该区间按两个时钟的 `error` 和会话的 `correlation.window` 放宽 |
| `inferred` | `probable`，0.4（或 0.3） | 同上，但时间为 anchored |
| 任一 | `ambiguous`，0 | 有多个作业符合，或片段与动作日志的 `gap` 重叠（此时 `action_log_gap` 是 `alternatives` 之一）：每个候选一个对应，不做选择 |

时钟映射为 estimated 时，probable 的 confidence 降低 0.2。位于 unsynced 时钟上、处于 `lost` 区间内、没有时间、或只符合其他 epoch 作业的片段不会建立对应，而是连同原因（`clock_unsynced`、`no_time`、`no_operation_in_window`、`action_log_gap`、`epoch_mismatch`）列入索引的 `unresolved`。没有任何对应片段的作业为 `no_trace`；图纸中不存在的元素为 `missing_element`。

## 查询 {#queries}

| 查询 | 命令行 | 回答 |
|---|---|---|
| 元素（queryGeometry） | `--element ID` | 其作业和事件、与之对应的片段及每个对应 |
| 作业（queryOperation） | `--operation ID` | 其元素、事件、片段和对应 |
| 时间（queryTimeRange） | `--time FROM..TO [--clock ID]` | 与该区间重叠的作业、事件和片段；默认参考时钟，无法映射的时钟会被拒绝 |
| 代码（queryInstruction） | `--pc`、`--range LOW..HIGH`、`--function`、`--line FILE:LINE`，配合 `--build-id` | 执行它的片段及其对应、作业和元素 |

片段分页返回：`total`、`returned`、`omitted` 和 `next_cursor`（`--limit`、`--cursor`；最多为会话的 `max_results`）。没有片段的回答为 `empty` 并附 `reasons`；只读了一部分的流列在 `partial_streams` 中。Rust 中为 `query`、`query_element`、`query_operation`、`query_time` 和 `query_address`。AI 代理可通过 `docsvg mcp` 的只读工具 `firmware_trace` 做同样的事。

## 拒绝与分开保存 {#refusals}

| 拒绝 | 条件 |
|---|---|
| `run_mismatch`、`revision_mismatch`、`calibration_mismatch`、`frame_mismatch` | 动作日志或跟踪属于另一次运行、另一个图纸版本（`source.sha256`、`source.rendition`、`scene_revision`）、标定或坐标系：要比较时请作为另一次运行单独建立索引 |
| `build_id_mismatch` | 另一个构建的跟踪，或查询另一个构建的地址：另一个构建中的同一地址是另一段代码 |
| `stale_document`、`stale_display` | `--svg` 给出的图纸不是会话（或索引）所记录的版本 |
| `host_clock_order`、`clock_mismatch`、`unknown_stream`、`duplicate_stream` | 流位于主机接收时钟上、与声明的时钟不同、未声明或重复给出 |
| `build_id_required`、`stream_required`、`unsupported_format` | 格式不记录构建 ID 且流未声明、格式不含流名却未用 `STREAM=` 给出、本构建没有该适配器 |

另一个构建的符号表，或与会话 `symbols_sha256` 内容不同的符号表，不会被拒绝，但也不会被使用：片段保留地址，`symbol` 为 `symbols_mismatch`，不编造函数名。`stripped`、`unknown_symbol`（没有符号覆盖该地址）和 `inlined`（附内联函数名和行号）也以同样方式报告。

## 上限、不完整输入与取消 {#limits}

会话的 `limits` 限定每个文件读取的字节数（`max_input_bytes`）、每个流的记录数（`max_records`）、保留的片段数（`max_spans`）和每次回答的片段数（`max_results`）。达到上限即停止读取，流的报告说明从哪一行起、因何省略（`omitted`）。损坏的行被跳过并列出（`corrupt`），写到一半被截断的最后一行为 `truncated`，由此缺失的 sequence 为 `sequence_gaps`；与之相邻的片段为 `partial`。此时索引为 `partial`（退出码 1），所有有效记录都会保留。Rust API 接受一个用于取消的 `AtomicBool`：已读取的内容保留，索引为 `cancelled`。片段按流和 epoch 归入 `chunks`，带有 sequence 和参考时间范围，因此时间查询会跳过区间之外的 chunk。

## 适配器 {#adapters}

`InstructionAdapter` 把一种跟踪格式读成指令记录。`docsvg trace adapters` 列出它们：

| 适配器 | 状态 |
|---|---|
| `jsonl` | 上文所述的 docsvg 自有格式；已实现并经过测试 |
| `renode-text` | Renode execution tracing 的 `PC` 或 `PCAndOpcode` 模式（每行 `0xPC: 0xOPCODE`）。未验证：根据 Renode 的文档编写，未用 Renode 的实际输出核对。它不记录构建 ID、时间或标记，因此由会话中的流声明 `format` 和 `build_id`，索引会标出 `declared_build_id` 和 `unverified_adapter`，其片段不会按时间建立对应 |
| `itm-swo`、`etm`、`qemu-exec` | 仅有说明，未实现 |

`docsvg trace import TRACE --session SESSION --stream ID --output FILE` 把任一适配器读到的内容写成 docsvg 的 JSON Lines，并输出流的报告。要按 ID 精确对应，请让固件在每个作业的开始和结束时输出带有所给作业 ID 的标记（例如 ITM stimulus 写入或 semihosting 调用），再转换为 `marker` 记录。

## 注意事项 {#pitfalls}

> [!WARNING]
> 对应不是原因。`probable` 表示指令在某个作业的时间窗口内运行，并不表示是它们让机器停下。

> [!WARNING]
> 时钟必须连同误差范围一起声明。unsynced 的设备时钟不会产生任何时间对应；把映射声明得比实际更窄，会把本应 ambiguous 的情况变成错误的 probable。

> [!WARNING]
> 其他图纸版本、标定或固件构建的日志会被拒绝，而不是被转换。请作为另一次运行单独建立索引，再比较两个索引。

> [!WARNING]
> Renode 适配器未经验证。依赖它之前，请用结果已知的运行核对其流报告和片段。

## 相关页面 {#related}

- [仿真测试](simtest.md)：来自同一图纸的测试契约，以及图纸的 document revision 和 display revision。
- [锚点与注释](annotations.md)：转换后文档的元素 ID、选择器和版本。
- [面向 AI 提示的 SVG](ai.md)：MCP 服务器及其他工具。
- [功能一览](capabilities.md)：各运行时提供的功能。
