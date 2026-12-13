# 在设备图上显示现场观测

`docsvg binding` 把设备图上的仪表、显示器和阀门绑定到设备和测点，在图纸上显示记录下来的现场观测，并跟踪哪些测点需要重新观测。

binding 文档写明图纸上的哪个元素（用 SDK 的[选择器](annotations.md)查找，通常是图上印的仪表位号）是哪台设备的哪个测点、单位是什么、什么范围或状态是正常的。`binding evaluate` 套用观测（数值或状态、采集时间和接收时间、图片以及数值的来源），把每个已绑定的元素按其状态的颜色画在页面上。读数缺失、无法读取、过旧、单位无法换算或在图上找不到的测点会与数值区分开，并生成重新观测请求。图纸改版后，`binding reanchor` 把绑定迁移到新版本，并把需要人重新放置的绑定挂起。

## 开始之前 {#before}

- `PATH` 中可用的 `docsvg`。参见[安装](installation.md#cli)。
- docsvg 能读取的图纸：SVG、PDF 或其他格式。SVG 和 PDF 在转换中不保留元素 id，因此绑定通过仪表位号文字（`TextQuoteSelector`）查找元素。
- 以 JSON Lines 写的观测，每行一条，来自巡检、历史数据库或测试数据。docsvg 只读取它们，不与机器人、相机或读数模型通信。

## 在图纸上显示观测 {#evaluate}

```bash
docsvg binding evaluate binding.json --drawing skid-rev-a.svg \
  --observations observations.jsonl --now 2026-12-01T10:00:00Z \
  --capability gauge-photo --output state
```

```text
4 binding(s) at 2026-12-01T10:00:00Z: 1 missing, 1 ok, 1 stale, 1 unreadable; 3 re-observation request(s) ready, 0 held; drawing current; written to state
  PG-101           unreadable   unreadable (glare) (inferred)
  LG-201           stale        55 % (inferred)
  TI-301           ok           61.2 degC (device_reported)
  XV-401.position  missing      no observation (no observation)
  set aside obs-030: foreign_site
```

文件夹中包含：

| 文件 | 内容 |
|---|---|
| `state.json` | 每个绑定：元素的位置、状态、按绑定单位的数值、所用观测（时间、来源、图片、校准版本）、经过时间，以及当前读数不可用时最后一个可用值。还有被搁置的观测及原因。 |
| `requests.json` | 重新观测请求，分为可发送（ready）和挂起（held）。 |
| `overlay-page-0001.svg` | 未改动的页面，上面按状态颜色框出每个已绑定元素，并标注数值、来源和经过时间。推断值标为 `estimated`，从录像读出的值附上其时间（`video 0:12–0:14.5`）。虚线表示推断值或过旧的值；无法放置的绑定列在页面底部。 |
| `annotations.json` | 同样的状态，写成 SDK 标注 sidecar，可供 `docsvg annotate` 等使用。 |

`docsvg binding check binding.json --drawing skid-rev-a.svg` 在没有观测的情况下检查文档，并在图上查找每个元素。

## binding 文档 {#document}

```json
{
  "format": "document-svg/observation-binding", "version": "1.0",
  "binding_revision": 3, "site": "plant-a",
  "drawing": {"document_id": "pump-skid-1", "source_sha256": "61837d7b…", "display_revision": "Rev A"},
  "view": {"revision": "thresholds-2", "stale_after_seconds": 3600, "locale": "en"},
  "bindings": [{
    "binding_id": "b-pg-101", "equipment_id": "P-101", "point_id": "PG-101",
    "selectors": [{"type": "TextQuoteSelector", "exact": "PG-101"}],
    "kind": "number", "unit": "kPa", "decimals": 0, "expected": {"min": 300, "max": 500},
    "observe_with": "gauge-photo",
    "basis": {"method": "tag-text", "confirmed": true, "by": "inspector-1"},
    "revision": 2
  }]
}
```

- **版本。** 图纸的 SHA-256 和图面版本、绑定集合（`binding_revision`）、每个绑定（`revision`）和显示设置（`view.revision`）各有自己的版本。新的读数不改变其中任何一个；修改阈值只改变显示设置的版本。
- **站点。** 设备 id 属于某个站点。来自其他站点的观测即使设备 id 相同也会被搁置。
- **一个测点对应一个元素。** 同一设备、同一测点有两个绑定是错误。在图上匹配到多处的位号是有歧义的，保持未解析，不做猜测。
- **状态。** `state` 类型的绑定列出 `states` 和 `expected_states`；不在列表中的读数视为无法读取，不在正常状态中的为 `unexpected_state`。

模式文件是 `schemas/observation-binding-1.0.schema.json`（`docsvg binding schema`）。

## 观测 {#observations}

```json
{"observation_id": "obs-001", "site": "plant-a", "equipment_id": "P-101", "point_id": "PG-101",
 "observed_at": "2026-12-01T09:40:00Z", "received_at": "2026-12-01T09:40:05Z", "clock": "synced",
 "camera_id": "arm-cam", "evidence": [{"kind": "image", "uri": "images/obs-001.jpg"}],
 "value": 4.05, "unit": "bar", "provenance": "inferred", "confidence": 0.82,
 "source": {"adapter": "recorded", "device": "patrol-1", "model": "gauge-reader"}}
```

`provenance` 表示数值的来源：`measured`（经过校准的传感器）、`device_reported`（从数字设备读出）、`inferred`（例如由模型从图片推断）或 `manual`（人工输入）。它会保留在状态、叠加层和 sidecar 中。`status` 不是 `ok`（`unreadable`、`no_image`、`glare`、`occluded`、`target_not_found`、`unit_unknown`）的观测不带数值，任何状态都不会显示为 0。

以录像为依据的 evidence 写明所依据的片段：`{"kind": "video", "uri": "round-12.mp4", "sha256": "<录像的 SHA-256>", "start_seconds": 12.0, "end_seconds": 14.5}`；录像本身从不嵌入。`notes` 保留听到的声音、被丢弃的数值等备注，从不当作数值。两者都可省略，因此以前写的观测文件照常读取。

## 状态与读数的顺序 {#states}

| 状态 | 有无数值 | 含义 |
|---|---|---|
| `ok` | 有 | 在正常范围或状态之内。 |
| `out_of_range`、`unexpected_state` | 有 | 在其之外。 |
| `stale` | 有（标为过旧） | 比 `stale_after_seconds` 更旧。 |
| `missing` | 无 | 该测点没有观测。 |
| `unreadable` | 无 | 最新的观测无法读取；最后一个可用值另存在 `last_valid` 中。 |
| `unit_mismatch` | 无 | 没有单位、未知单位或类别不同的单位（例如百分比的液位以米给出）。 |
| `unresolved` | 不绘制 | 找不到元素、找到多处，或图纸不是创建绑定时的版本。 |

当前读数是来自不被认为有误的时钟、`observed_at` 最新的观测；时间相同时按接收顺序，再按 id。晚到但更早采集的观测不会取代较新的观测，而是列在 `arrived_late` 中。只有当某测点的所有观测都没有可用的采集时间时，才按接收顺序决定，并在状态中注明。`--now` 设定判断读数的时间；在此之后接收的观测会被排除，因此记录的观测流可以回放到任意时刻。省略时使用最新的 `received_at`。单位按固定表（压力、温度、长度、比例、流量、频率、电压、电流）换算，并与读数的可信度分开判断。

## 把绑定迁移到图纸的新版本 {#reanchor}

```bash
docsvg binding reanchor binding.json --from skid-rev-a.svg --to skid-rev-b.svg \
  --display-revision "Rev B" --output binding-rev-b.json
```

```text
2 resolved, 1 orphaned, 1 ambiguous of 4; binding revision 3 -> 4; written to binding-rev-b.json
```

每个绑定通过 SDK 的重新锚定（依次按源 id、元素 id、文字、未变化的几何）迁移，并在新版本上重新解析。在一处找到的绑定会迁移；消失的（`orphaned`）或在多处找到的（`ambiguous`）保留旧选择器、标为未确认，并带上列出候选的 `anchor_review`，因此在有人选定元素之前其读数显示为未解析。每个绑定的版本都加一。只要有需要人工处理的绑定，退出码就是 1。

## 重新观测的请求与结果 {#requests}

请求包含站点、绑定、设备、测点、原因（`missing`、`unreadable`、`unit_mismatch`、`stale`、`out_of_range`、`unexpected_state`）、所需的类别、单位和能力、创建请求时的绑定版本和图纸，以及之前的观测。其 id 是这些内容的哈希，因此重新评估会得到相同的 id，而不是新的请求。元素未解析、对应关系未确认、图纸已变更，或执行方缺少所需能力（`--capability`）时，请求为 `held`（挂起）。

```bash
docsvg binding reconcile --binding binding-rev-b.json --ledger ledger.json \
  --requests state/requests.json --results results.jsonl --output ledger.json
```

台账按 id 把结果与请求对应。重复提交的请求和收到两次的结果只计一次；同一请求的不同结果添加在第一个结果旁边；未知请求的结果单独保留。绑定的版本或图纸已变、或绑定已不存在的请求为 `superseded`，不应再发送；仍然到达的结果连同其观测一起记录。结果是一行，例如 `{"request_id": "rq-…", "status": "completed", "observation_ids": ["obs-101"], "reported_at": "…", "binding_revision": 3}`；执行请求的机制及其带回的观测由使用方提供。

## 从巡检视频读取 {#video}

能观看巡检录像的模型（找出仪表出现的片段、用更高的 fps 或 crop 再看、听到报警声）可以替你读取图纸上的仪表。docsvg 负责写提问、把回答变成观测，并像其他观测一样评估；它不调用模型，也从不读取、上传或嵌入视频。

```bash
docsvg binding video-question binding.json --recording round-12.mp4 \
  --duration-seconds 180 --output question.json
```

提问按测点列出图纸上印刷的位号、设备、标签、单位，以及状态测点可能的全部状态。它**从不**包含正常范围或正常状态，以免读数被它们牵引；有测试检查这一点。提问中还有固定的说明（`prompt_version`）和回答的 schema（`docsvg binding schema --readings`，`schemas/inspection-video-readings-1.0.schema.json`：所有字段必填、可选的写 `null`，可用于 strict 模式的 Structured Outputs）。`--recording` 只用于计算哈希；也可以用 `--recording-sha256` 直接给出哈希。`--requests state/requests.json` 只询问可发送请求的测点（下一次巡检）。

把提问和视频发给模型的是你的应用，并且只在你决定录像可以离开现场时才发送。回答中的每条读数包括测点、数值和单位或状态（`glare`、`occluded`、`unreadable`、`no_image`、`target_not_found`、`unit_unknown`）、可信度、是看到的还是只听到的，以及带 `start_seconds` 和 `end_seconds` 的 `evidence`；声音放在 `audio_cues` 中。

```bash
docsvg binding import-video binding.json --answers answers.json \
  --recording round-12.mp4 --question question.json \
  --started-at 2026-12-01T09:55:00Z --clock synced --received-at 2026-12-01T09:58:00Z \
  --model video-reader --run-id run-1 --output video-obs.jsonl --report import.json
```

```text
6 reading(s): 4 observation(s) (3 value(s), all inferred; 1 status(es)), 2 dropped, 0 point(s) not answered, 3 sound(s) kept as notes; written to video-obs.jsonl
  dropped #1 "PG-101": only heard: kept as a note, since a sound is never taken as a value
  dropped #5 "PI-999": the binding has no such point or tag
```

- **所有数值都是 `inferred`**，无论回答怎么说；`source` 中保留适配器（`inspection-video`）、模型和 run id。
- **时间。** `observed_at` 是 `--started-at` 加上读数的 `start_seconds`，`--clock` 是录像设备的时钟。`unsynced` 的时钟与其他观测一样不用于排序；没有 `--started-at` 时不写 `observed_at`，按接收顺序排列。
- **不编造数值。** 绑定中没有的测点（按测点 id 或位号）、没有秒数或超出 `--duration-seconds` 的读数、只听到的数值都不会成为观测，并连同原因列在报告的 `dropped` 中。提问了但没有回答的测点没有观测，因此显示为 `missing` 或其上一次读数，并列在报告的 `not_answered` 中。带有 `ok` 以外状态的数值被丢弃，没有数值的 `ok` 和未知状态记为 `unreadable`，这些都会写进观测的 `notes`。无法换算单位的数值由 `evaluate` 判为 `unit_mismatch`。
- **声音是备注。** 报警、异响或有人念出仪表读数，都保留在报告和该测点观测的 `notes` 中，从不当作数值。

然后照常评估。叠加层为每个数值标注 `estimated` 和视频时间（`ok · estimated · video 0:12–0:14.5 · 4 min ago`），推断值的框保持虚线，并写入 `data-video-start-seconds`、`data-video-end-seconds` 和 `data-video-sha256`；`annotations.json` 以 `media_time_range` evidence 引用该片段。

```bash
docsvg binding video-requests binding.json --state state/state.json --output film-next.json
```

把重新观测请求列为下次巡检要拍摄的仪表，可发送的在前，每项附上位号以及上次录像中读取它的片段（`last_seen`）。它们仍然只是观测请求：从不操作设备或移动机器人。

## 从 Rust 和 AI 智能体使用 {#api}

```rust
use document_svg::binding::{self, EvaluateOptions};

let document = binding::parse_document(&std::fs::read_to_string("binding.json")?)?;
let drawing = binding::index_drawing("skid-rev-a.svg".as_ref(), &document)?;
let observations = binding::read_records("observations", &std::fs::read_to_string("obs.jsonl")?)?;
let evaluated = binding::evaluate_drawing(&document, &drawing, &observations, &EvaluateOptions::default())?;
for state in &evaluated.evaluation.states {
    println!("{} {} {}", state.point_id, state.state.name(), state.display);
}
```

另外两步是 `binding::reanchor_bindings` 和 `binding::reconcile`；巡检视频用 `binding::video_question`、`binding::import_readings` 和 `binding::video_requests`（模块 `binding::video`）。`binding::adapter` 中有 `ObservationSource` 和 `ReobserveExecutor` trait、记录的 JSONL 适配器以及用于测试的确定性假实现。`docsvg mcp` 提供 `evaluate_bindings`，以图片返回叠加层、以 JSON 返回评估结果，不写入任何文件。

## 注意事项 {#pitfalls}

> [!WARNING]
> **请求只是要求观测。** 评估和请求都不会操作设备或移动机器人。是否执行请求、如何执行以及做哪些安全检查，由 docsvg 之外的执行方决定。

> [!WARNING]
> **图上的位置不是现场的位置。** 图上的框是符号印刷的位置，不是仪表所在的位置。请通过设备 id 以及你自己的台账或地图找到仪表。

> [!WARNING]
> **推断值只是估计。** 从图片读出的数值即使在范围内也可能是错的。来源、可信度和图片都会保留，便于人工核对；docsvg 不判断读得好不好。

> [!WARNING]
> **模型对视频的读取未在此验证。** 测试中没有运行模型，回答是假的。模型能接受多长、多大的录像，以及透过手抖、反光或脏污玻璃能把仪表读得多好，都还不知道；不要把可信度当作准确度。只有在组织规定允许并且你确实要发送时，才把现场录像发给外部服务。

> [!WARNING]
> **现场的表现只能靠现场测试确认。** docsvg 使用合成图纸、记录的观测和假的执行方进行测试。与机器人、相机和模型的集成、现场的时钟同步以及校准都未在此验证。

## 相关页面 {#related}

- [锚点与标注](annotations.md)：绑定所依赖的清单、选择器和重新锚定。
- [用于 AI 提示词的 SVG](ai.md)：`evaluate_bindings` 和其他 MCP 工具。
- [命令行](cli.md)：其他所有命令和选项。
- [用数据生成制作物的模板](templates.md)：书写数值时所用的类型化数值和区域格式。
