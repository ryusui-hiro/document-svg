# 用于推理的可视化工作区

`docsvg workspace` 保存一页场景，由模型、人或规则通过带类型的几何操作来修改；它精确测量重叠、边距、距离和角度，并记录每一次修改，以便重放。

这个想法来自 [Visual Sketchpad（NeurIPS 2024）](https://papers.neurips.cc/paper_files/paper/2024/hash/fb82011040977c7712409fbdb5456647-Abstract-Conference.html)：多模态模型一边推理一边画图。这里的图是由矩形、文字、线、分组和连接线组成的[可视化规格](compose.md)场景。模型提出操作，docsvg 执行并画出结果，再根据画出的轮廓回答几何问题，测量值从不靠看图估计。docsvg 不调用模型，本页也不声称 docsvg 达到了论文中的效果。

## 开始之前 {#before}

- 高于 2.3.0 的 docsvg，或仓库的检出。参见[安装](installation.md)。
- 起点场景：一个可视化规格文件（参见[用可视化规格生成图](compose.md)），或只给出画布大小。
- `docsvg workspace schema` 会打印 JSON Schema，与仓库中的 [`schemas/workspace-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/workspace-1.0.schema.json) 相同，描述工作区文档、调用、操作、查询、任务和代理的回合。

## 创建并修改工作区 {#start}

<!-- tabs -->
### 命令行

```bash
docsvg workspace init sheet.scene.json --task sheet.task.json --output plan.json
docsvg workspace apply plan.json call.json
docsvg workspace query plan.json queries.json
docsvg workspace render plan.json --output plan.svg --png plan.png --region 0,0,240,180
```

### Rust

```rust
use document_svg::workspace::{parse_request, Workspace};

let workspace = Workspace::from_scene_json(&scene_json, None).map_err(|d| d[0].to_string())?;
let call = parse_request(r#"{"expected_revision": 0, "units": "px", "actor": "ai",
    "ops": [{"op": "move_to", "id": "a", "x": 60, "y": 50}]}"#).map_err(|d| d[0].to_string())?;
let applied = workspace.apply(&call)?;
println!("revision {}: {:?}", applied.revision, applied.diff.changed);
```
<!-- /tabs -->

`call.json` 是一次调用：它基于哪个 revision、数值的单位、由谁修改，以及按顺序执行的操作。操作要么全部成功，要么什么都不改变：

```json
{
  "expected_revision": 0,
  "units": "px",
  "actor": "ai",
  "author": "planner-v1",
  "ops": [
    {"op": "move_to", "id": "a", "x": 60, "y": 50},
    {"op": "add_line", "id": "guide", "from": [40, 80], "to": [440, 80], "style": {"stroke_dash": [4, 2]}},
    {"op": "note", "text": "a 与辅助线对齐", "about": ["a", "guide"]}
  ]
}
```

`apply` 会写回工作区（或写到 `--output`），并打印新的 revision、按元素 ID 列出的差异（新增、删除、修改；修改会列出变化的字段和前后的框）、布局警告以及任务报告。

## 操作 {#operations}

坐标是场景单位下的画布坐标，原点在左上角，y 向下；分组内的元素也一样，docsvg 会把它们换算成场景中保存的相对于分组的位置。

| 操作 | 作用 |
|---|---|
| `add_rect`、`add_text` | 添加矩形（可带标签）或文字，可用 `parent` 放进分组 |
| `add_line` | 添加两点之间的直线，例如辅助线 |
| `connect` | 在两个元素之间添加连接线，元素移动时它会跟随 |
| `group`、`ungroup` | 把同级元素放进一个不可见的新分组，或解散分组，画布上不移动任何东西 |
| `move_by`、`move_to`、`resize` | 移动元素（分组连同其中所有元素），或改变大小 |
| `remove` | 删除元素及其子元素，以及指向它们的连接线和关系 |
| `set_text`、`set_style` | 修改标签，或叠加样式字段 |
| `snapshot`、`restore` | 以名称保存场景，或让保存的场景重新成为当前场景 |
| `set_task`、`note` | 设置或清除任务；记下备注或模型的判断，与执行者一起保存，绝不算作测量值 |

除此之外不执行任何东西：调用是按这些操作检查的 JSON，场景和调用都不能携带代码。

## revision 与冲突 {#revisions}

每次被接受的调用都会让 `revision` 加一，并在日志中记录执行者（`manual`、`ai`、`imported` 或 `rule`）、操作和所得场景的 SHA-256。`expected_revision` 与当前 revision 不同的调用会被拒绝，什么都不改变：

```text
conflict: the call was made on revision 0, but the workspace is at revision 1
- revision 1 by Manual: move_to on b
Nothing was changed. Read the workspace again and make the call on revision 1.
```

正因如此，人和模型可以共用一个场景：人在浏览器里移动的东西，不会被没看到这次修改的模型覆盖。模型重新读取工作区，从当前 revision 继续。`docsvg workspace apply` 遇到冲突时以退出码 3 结束，调用无效时以 1 结束，并且在写入前会再次检查文件的 revision。

## 测量而不是猜测 {#queries}

`docsvg workspace query plan.json queries.json` 根据画出的几何回答一个查询 JSON 数组：

| 查询 | 回答 |
|---|---|
| `bbox` | 元素在画布上的框 |
| `distance` | 两个轮廓之间的最短距离和最近点；相接时为 0 |
| `intersect` | `disjoint`、`touching`、`overlapping`、`crossing`、`contains`、`within` 或 `equal`；两个矩形给出公共框和面积，两条线给出交点 |
| `contains` | 一个是否包含另一个，以及每一侧的边距（超出的一侧为负） |
| `angle` | 两条直线的夹角、锐角，以及延长线的交点 |
| `length`、`area` | 线或路径的长度、轮廓的周长；面积 |
| `connected` | 能否经由连接线或关系从一个元素到达另一个，以及路径 |
| `overlaps` | 指定 ID 之间或整个场景中所有重叠的组合，需要时也列出相接的组合 |
| `elements` | 框与区域相交的元素，每次 `limit` 个 |
| `task` | 任务报告 |

每个回答都带有 `source: "computed"`、场景的 `units` 和 `exactness`：

- `exact`：矩形、图片（其框）、菱形、直线与折线、连接线路径。
- `approximate`：椭圆（用 64 边形近似；面积是精确的）、圆角（用框）、含曲线或多段的路径（外接矩形）、文字（文字框而不是字形）、分组（外接框）。`reasons` 会说明原因。
- `unknown`：无法回答的查询，例如曲线的角度，并附带错误。

边在 `tolerance`（默认 0.001 单位）以内视为相接。框保存到 1/1000 单位，更细的容差没有意义。

## 在纸张上排布的任务 {#task}

第一个任务是把矩形排布到一张纸上：

```json
{"kind": "place_on_sheet", "sheet": "sheet", "items": ["a", "b", "c"], "margin": 10, "gap": 5}
```

报告列出每个部件是否在纸张内以及各边边距；超出纸张的部件（`outside`）；离边缘比 `margin` 更近的部件；重叠的组合及公共面积；间距小于 `gap` 的组合；以及不存在的 ID。只有这些都没有时 `solved` 才为 true。仅仅相接的边不算重叠，但比任何正的 `gap` 都近。

## 快照、分支与重放 {#history}

- `snapshot` 和 `restore` 在一个工作区内保存并恢复命名的状态；恢复的差异会列出回来的和消失的元素。
- `docsvg workspace fork plan.json --snapshot plan-a --output plan-b.json` 创建一个从快照（或当前场景）开始记录日志的新工作区，用来并排尝试另一个方案。`base.forked_from` 记录它的来源。
- `docsvg workspace replay plan.json` 把日志重新应用到起点，检查每次调用是否得到记录的场景，以及最终是否是相同的状态和逐字节相同的 SVG。在工作区之外修改过的场景与日志不再一致，读取时会被拒绝；请把它分支出来开始新的日志。

## 给模型看的视图 {#views}

`docsvg workspace render` 写出 SVG（每个元素都是 `id` 为其元素 ID 的 `<g>`），需要时也写 PNG，并打印结构：revision、框与区域相交的元素（框、线的点、exactness）以及任务报告。`--region X,Y,W,H` 裁剪视图，`--limit` 限制列表长度，被截断时会给出 `truncated` 和总数。通过 MCP 和 Rust，SVG 超过 2 MiB 时会从视图中省略并说明原因。

限制：每次调用最多 200 个操作、100 个查询；日志最多 10,000 条（之后请分支）；快照 64 个；备注 1,000 条；每次列出 1,000 个元素；每次回答 1,000 个重叠组合；工作区文件 32 MiB。另外还有可视化规格本身对元素数、嵌套深度和文字长度的限制。

## 代理与评估 {#agents}

docsvg 从不调用模型。应用把模型放在 `WorkspaceAgent` trait 之后：每个回合收到一个 `Observation`（revision、任务、视图以及上一回合调用的结果），返回工具调用（`apply` 或 `query`）、是否认为已经完成，以及它测得的用量。`run_agent` 执行这些调用，每回合用 docsvg 自己的几何检查任务，在任务解决、代理结束或达到上限时停止。

`FakeAgent` 按回合列表作答，因此测试和 CI 不需要模型、密钥或下载。把同样的列表写成文件，也可以从命令行运行：

```bash
docsvg workspace run plan.json --turns turns.json --observe structure
```

`--observe` 在同一任务上要比较的三种条件中选一种：

| 条件 | 代理看到的内容 | 查询 |
|---|---|---|
| `structure` | 无图：元素列表、任务报告和查询回答 | 回答 |
| `image` | 只有图 | 拒绝，并计为 `not_allowed` |
| `image_and_structure` | 图、元素列表、报告和查询回答 | 回答 |

报告记录 `solved`（docsvg 的判定，而不是代理的声称）、停止原因、回合数、调用数、执行/拒绝/冲突的调用数、查询数、revision、耗时以及用量合计（应用报告的输入输出 token 和费用）。

使用真实模型的评估是可选的，在 CI 之外进行。要比较这些条件，请用相同的模型和上限，在每种条件下把相同的任务各运行若干次，并为每次运行记录：是否解决、回合数和调用数、被拒绝和冲突的调用、时间，以及服务商计费的 token 和费用。把模型、提示词版本和日期与结果一起保存；本仓库不会把这类结果当作已经达成来报告。

## 浏览器与 MCP {#browser}

WebAssembly 包提供 `workspace_apply(workspaceJson, callJson)`、`workspace_query`、`workspace_render`（SVG 和结构）、`workspace_replay` 和 `workspace_schema`，因此人在浏览器中的编辑就是在同一 revision 上 `actor: "manual"` 的调用。PNG 只能由原生渲染器生成，能力表中也是这样写的。

`docsvg mcp` 提供 `workspace_render`（PNG 或 SVG 以及结构，只读）、`workspace_query`（只读）和 `workspace_apply`（一次调用；给 `path` 时就地更新服务器文件夹中的文件，给 `workspace` 时返回新的文档）。

## 注意事项 {#pitfalls}

> [!WARNING]
> 测量值的精确程度以 `exactness` 为准。椭圆、圆角、曲线、文字和分组是用替代形状测量的；依赖很紧的排布之前请先看 `reasons`。

> [!WARNING]
> 文字按固定字符宽度而不是字体排布，因此文字框可能与浏览器的绘制不同。与文字的重叠是近似的。

> [!WARNING]
> 其他单位的调用会被拒绝而不是换算。请用场景的 `units` 给出坐标；发生冲突后请重新读取 revision，而不是重复同一个调用。

> [!WARNING]
> 手工修改文件中的场景会破坏日志，读取时会被拒绝。请把修改作为调用进行，或把修改后的场景分支成新的工作区。

## 相关页面 {#related}

- [用可视化规格生成图](compose.md)：场景的格式以及它如何绘制。
- [锚点与标注](annotations.md)：已转换文档上的元素 ID 与坐标空间。
- [用于 AI 提示词的 SVG](ai.md)：MCP 服务器及其他工具。
- [功能一览](capabilities.md)：各运行时提供的功能。
