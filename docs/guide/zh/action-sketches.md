# 面向机器人策略的动作草图

`docsvg sketch` 把人或 vision-language-action 模型在相机画面上画的框、点和箭头保存为有类型、有版本的契约（RFC [#325](https://github.com/ryusui-hiro/document-svg/issues/325)）：检查它，画成可编辑的 SVG 叠加图，把手工修改过的 SVG 读回为补丁，在图像像素、视图和文档页面之间转换坐标而不混用，并为 Action-Sketcher 这类读取草图的策略编码。

草图是基于一个固定观测的计划，不是机器人指令。它保存观测的 ID 和 SHA-256、显示与 viewport 的版本、计划版本、每一部分由谁（或什么）画出，以及是否经人确认。物理坐标只来自你提供的标定，每个位置都说明是已解析、有歧义、缺少深度，还是基于旧的标定。这里不运行任何模型，也不向机器人发送任何东西：策略只有录制的响应和一个假适配器。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或仓库的检出。参见[安装](installation.md)。
- 一份草图。JSON Schema 是 [`schemas/robot-sketch-0.1.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/robot-sketch-0.1.schema.json)，也可用 `docsvg sketch schema` 输出。它描述草图、补丁、录制、策略配置、录制的策略响应、标定和回执。0.1 版是提案，可能变化。
- 仓库自制的夹具 `tests/fixtures/action-sketch/`（要放置的杯子、从上方擦拭的托盘、失败用例和两份录制），由 `scripts/generate-action-sketch-fixtures.py` 写出。其中没有相机图片、模型输出或数据集样本。

## 检查、绘制、编辑、replay {#quick}

<!-- tabs -->
### 命令行

```bash
# 检查草图，以及演示用 Action-Sketcher 配置接受什么
docsvg sketch validate place-cup.sketch.json --profile

# 编辑用叠加图（元数据中带草图）、策略用图片和清单
docsvg sketch render place-cup.sketch.json --background frame.png --output out

# 读回手工修改过的叠加图：有类型的补丁和应用后的草图
docsvg sketch import out/overlay.svg --output edited.json --patch-output edit.json

# 应用基于当前版本的补丁；基于其他版本则是冲突
docsvg sketch patch place-cup.sketch.json edit.json --output next.json

# 会交给策略什么，以及录制的响应意味着什么
docsvg sketch encode place-cup.sketch.json
docsvg sketch decode place-cup.sketch.json response.json --output proposed.json

# 重放录制并检查每个事件的预期结果
docsvg sketch replay place-cup.recording.json
```

### Rust

```rust
use document_svg::action_sketch::{self, ValidateOptions};

let text = std::fs::read_to_string("place-cup.sketch.json")?;
let (sketch, report) = action_sketch::validate_text(&text, &ValidateOptions::default());
for issue in &report.issues {
    println!("{} {} {:?}", issue.code, issue.path, issue.primitive_id);
}
if let Some(sketch) = sketch {
    let overlay = action_sketch::render(&sketch, &Default::default())?;
    std::fs::write("overlay.svg", overlay.svg)?;
}
```
<!-- /tabs -->

对 `tests/fixtures/action-sketch/place-cup.recording.json` 运行 `replay`，每个事件输出一行，结尾如下：

```text
 36 check-receipt    superseded plan_revised newer_observation
 37 policy-request   conflict
 ...
 42 check-receipt    stale calibration_changed newer_observation freshness_expired
place-cup-01: 42 events, 0 mismatches (profile action-sketcher-libero-demo@0.1-demo, clock recording-01)
```

当草图无效、补丁被拒、位置未解析、响应被拒或事件不匹配时，`validate`、`patch`、`resolve`、`decode` 和 `replay` 以 1 退出；文件无法读取时以 2 退出。

## 草图 {#sketch}

| 部分 | 内容 |
|---|---|
| `sessionId`、`taskId`、`stepId`、`sketchId`、`planRevision` | 是哪个计划；每次接受的编辑产生新版本，并带有 `provenance.parentRevision` |
| `referenceObservationId`、`observation` | 计划所依据的固定画面：ID、相机、拍摄时间与时钟域（`synced`、`unsynced`、`unknown`）、序号、尺寸、标定 ID 和版本 |
| `source` | 草图所画字节的 `contentHash`；文件名只供人看，从不用来识别来源 |
| `display` | `displayAssetRevision`（显示什么、放在哪里）、`viewportRevision`（仅缩放、平移、设备像素比）、`imageToView` 及其来源 `steps`：`crop`、`resize`、`letterbox`、`rotate`、`mirror` |
| `space` | `image-pixel`（px）、`page-pt`（pt）或 `drawing-unit`，原点在左上。物理坐标系从不作为草图空间 |
| `primitives` | `box`（`xyxy`）、`point`（`xy`）、`translation-arrow`（`fromPointId`/`toPointId` 或 `from`/`to`）、`path`（`points`）、`rotation-cue`（中心、`axis`、`axisFrame`、`direction`），各有稳定的 `id`、`label`、`objectTrackId` 和来源 |
| `relations` | `part-of`、`move-to`、`avoid`、`inspect`：语义层，从不从形状推断 |
| `intent` | `operation`、`targetRef`、`destinationRef`、`resolution`（`image-only` 或 `frame-resolved`）；指示文本只显示和传递，不是指令 |
| `provenance`、`review` | `human-drawn`、`human-edit`、`model-proposed`、`imported-svg`、`recorded` 或 `simulator`；`proposed`、`confirmed` 或 `rejected`，确认只对其 `planRevision` 和 `contentHash` 有效 |

内容哈希不含 `review` 和 viewport，所以缩放不会改变人确认过的内容或回执的依据。

## 校验 {#validation}

每个问题都有代码、JSON 路径和相关图元。错误使草图无效，警告不会。

| 代码 | 含义 |
|---|---|
| `non_finite_number`、`invalid_json`、`unknown_field`、`missing_field` | NaN 或 Infinity、损坏的 JSON、该版本没有的字段、缺少必需字段 |
| `unknown_primitive`、`unknown_relation` | 此版本不认识的种类；不绘制也不猜测 |
| `inverted_box`、`degenerate_arrow`、`out_of_bounds`、`missing_frame` | 角点顺序颠倒、没有长度的箭头、图像外的坐标、缺少轴坐标系的旋转提示 |
| `dangling_reference`、`reference_kind_mismatch`、`duplicate_id`、`duplicate_track` | 引用不存在或种类不对、ID 或物体跟踪重复 |
| `point_outside_parent` | 与框有 `part-of` 关系的点在框外。没有此关系的目标点可在任何位置 |
| `observation_mismatch`、`invalid_hash`、`space_source_mismatch`、`unit_mismatch`、`transform_mismatch` | 计划指向另一画面、哈希不是 `sha256:`、空间与来源不符、单位不是该空间的、`imageToView` 与其步骤生成的不一致 |
| `unsupported_primitive`、`unsupported_relation`、`unsupported_intent` | 指定配置时：该策略不接受的内容 |
| `stale_confirmation`、`track_unresolved`、`clock_unsynced`（警告） | 对其他版本的确认、未解析的物体跟踪、未同步的时钟 |

## 叠加图与手工编辑 {#overlay}

`render` 写出 `overlay.svg`、`policy-raster.svg`（`--png` 另写 PNG）、`sketch.json` 和 `manifest.json`。叠加图把每个图元保留为规范坐标，放在以 `imageToView` 为变换的组中，带 `data-sketch-id` 和 `data-sketch-kind`，并把整份草图放在 `<metadata id="docsvg-robot-sketch">` 中。只有当背景的 SHA-256 与草图来源一致时才嵌入背景。

`import` 连同变换一起读回叠加图：在 SVG 编辑器中移动、缩放、添加或删除的形状，成为基于元数据中版本的补丁里的 `set-geometry`、`add` 和 `delete` 操作。两点之间的箭头随点移动；删除一个点会删除引用它的内容。没有元数据的 SVG 需要 `--base`。

策略用图片与叠加图分开绘制，使用配置自己的尺寸、颜色和线宽；清单说明画了什么、没画什么，以及画法未与策略的训练数据核对。

## 坐标 {#coordinates}

`project --to view|device|page` 把每个图元的规范坐标与投影后的坐标并列返回，并给出所用矩阵。页面坐标需要页面 ID 和图像所占矩形（`--page-id`、`--page-rect`）；默认不会放到任何页面上。视图、设备和页面坐标从不写回草图。

`resolve` 接收标定，返回每个位置在其坐标系中的结果和状态：

| 适配器 | 依据 | 说明 |
|---|---|---|
| `--planar` | 从图像到以米为单位的平面的单应矩阵 | 平面上的点为 `resolved`；框为 `ambiguous`（是物体，不是平面上的位置）；有效区域外为 `ambiguous` |
| `--pinhole` | 内参、相机到坐标系的矩阵和同一观测的深度样本 | 附近没有样本时为 `missing-depth`；镜头畸变为 `unsupported` |
| `--spatial` | 用于 drawing-unit 草图的 [`docsvg spatial map`](spatial.md) 的 `spatial.json` | 图纸哈希或标定版本不同时为 `stale-calibration` |

其他相机、图像尺寸、单位（`mm` 被拒绝而不换算）、坐标系手性或标定版本会使整份草图带理由地被拒绝。旋转提示从不映射：图像轴不是机器人轴。`cartesianIntent` 始终为 `refused`，因为草图不确定抓取、路径、接触力或关节轨迹。

## 策略 {#policies}

策略配置（`docsvg sketch profile` 输出演示配置）说明适配器接受和返回什么：图元和关系、图片尺寸和适配方式、动作维度和长度、单位、归一化、本体、环境、新鲜度上限、绘制风格，以及代码、权重和许可证的来源。演示配置描述的是 Action-Sketcher 的 LIBERO 设置，并未运行。

| docsvg | Action-Sketcher 回答键 | 状态 |
|---|---|---|
| `box` | `bbox` | 按描述，未经运行验证 |
| `point` | `point` | 按描述，未验证 |
| `translation-arrow` | `arrow` | 按描述，未验证 |
| `rotation-cue`（x 轴，顺时针） | `rotation_x_cw` | 按描述，未验证；其他轴不支持 |
| `path` | 无 | 不编码 |
| 关系、意图 | 无 | 指示文本放入提示词正文 |

`decode` 把录制的响应变为 `sketch-proposed`（新版本，`model-proposed`，等待审核）、`action-candidate`、`no-result` 或 `rejected` 之一。模式由响应的 `isAction` 决定；正文中的模式标记不授予任何东西。推理阶段一起返回的动作数组（参考代码在那里返回零）会被丢弃，不视为停止。针对其他会话、请求、观测或计划版本的响应，其他图片尺寸，形状、单位、归一化、本体或环境不同的动作，不完整或损坏的回答，以及未知键，都会带代码被拒绝。

## 回执与录制 {#replay}

校验会签发回执：记录其所依据的内容哈希、观测、显示资源版本、标定和策略。之后检查得到 `validated`、`superseded`（计划已修订）、`stale`（观测、相机、显示资源、标定、策略或会话已变，或按录制的时钟超过新鲜度上限）或 `unresolved`；仅 viewport 变化时仍然有效。指令带幂等键：同一键再次提交返回第一次的结果，同一键内容不同则为冲突，取消后的结果被丢弃。取消从不意味着机器人已停止。

录制是草图、校验、观测、标定、补丁、策略请求、取消、录制的响应、解析和往返转换的序列，每项带有应有的结果。`replay` 按录制的时钟检查它们；`metrics` 测量往返转换、叠加图与策略图片的一致性、可复现性、录制中发现的冲突，以及各规模的耗时（在本机测得）。这些都不是机器人的成功率；有数据时，`document_svg::action_sketch::metrics::summarize_runs` 会把仿真与实机、任务与子任务的成功分开统计。

## 注意事项 {#pitfalls}

> [!WARNING]
> 草图不是动作。框、点或箭头不确定深度、抓取、路径或力，这里的适配器也不会把它们变成机器人指令。请把解析后的草图交给你自己的规划器和安全层。

> [!WARNING]
> 与 Action-Sketcher 的对应遵循其公开的描述和代码，未经模型运行验证。策略用图片的颜色和线宽未与其训练数据比较；只有比较过时才设置 `verifiedAgainstTraining`。

> [!WARNING]
> 图像坐标不是机器人坐标。单位从不换算，图像中的旋转提示也从不视为机器人轴；请提供标定并读取每个位置的状态。

> [!WARNING]
> 文件名或拍摄时间相同的两帧是不同的观测。来源由 SHA-256 识别，观测由 ID 识别；基于其他观测的响应或补丁会被拒绝。

## 相关页面 {#related}

- [从平面图到机器人地图](spatial.md)：`resolve --spatial` 读取的标定。
- [机器人作业卡](work-cards.md)：每一步都依据文档中证据的任务。
- [从示范起草作业卡](demonstrations.md)：从人示范的录像起草卡片和草图。
- [用于 AI 提示词的 SVG](ai.md)：MCP 服务器的只读工具 `validate_action_sketch`。
- [功能一览](capabilities.md)：各运行时中的 `action_sketch` 操作。
