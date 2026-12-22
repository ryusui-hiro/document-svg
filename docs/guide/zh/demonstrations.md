# 从示范起草作业卡

`docsvg demonstration` 接收模型从人示范作业的录像中读出的步骤，逐一对照文档和平面图检查，并据此起草[作业卡](work-cards.md)和[动作草图](action-sketches.md)。

做一遍往往比写一张卡更快。模型能说出每一步何时开始和结束、搬动什么、放到哪里，但不能决定这一步是否允许。因此由人先列出物品、位置和上限；模型给出的每处引用都会在文档中重新查找；无法核实的内容会被安全保持拦住。docsvg 不调用模型，不发送任何内容，也不向机器人发出指令，更不会从人的动作中学习。

## 开始之前 {#before}

- 作业的文档，例如竣工图和作业标准，格式须是 docsvg 能转换的。
- 模型看过的帧。用其他工具从视频中取出，并在同一文件夹放置 `frames.json`。[`docsvg robotlog read`](robotlog.md) 写出的文件夹也可以。
- 若要检查禁入区域：[单元的地图](spatial.md)和相机的平面标定（`docsvg sketch resolve --planar` 读取的文件）。两者必须在同一坐标系中。

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 1.5, "file": "f03.png"}]}
```

## 说明可以列举什么 {#setup}

```json
{"schema": "document-svg/demonstration-setup", "schema_version": "1.0",
 "card_id": "tray-demo", "title": "Kit parts into tray T-1", "camera_id": "top-camera",
 "documents": [{"role": "drawing", "document_id": "DWG-T1"},
               {"role": "procedure", "document_id": "WS-12"}],
 "objects": [{"id": "P-101", "label": "Bracket", "kind": "part",
   "properties": {"mass": {"value": 120, "unit": "g",
     "source": {"document": "drawing", "quote": "P-101 mass 120 g"}}}}],
 "locations": [{"id": "T-1/A", "label": "Slot A",
   "source": {"document": "drawing", "quote": "Slot A"}}],
 "limits": [{"id": "max-payload", "parameter": "mass", "op": "at_most",
   "value": 0.5, "unit": "kg", "actions": ["pick", "place", "move"],
   "source": {"document": "procedure", "quote": "Max payload 0.5 kg"}}]}
```

物品、位置和上限都可以注明文档中的出处。引用会在文档中查找，数值也必须在引用中；缺少任何一项，命令都会以退出码 3 停止。文档有多页时要写 `page`。上限会与物品的属性、步骤给出的参数或 `duration`（该步骤在录像中的秒数）比较。上限只来自这个文件，从不来自模型。

```bash
docsvg demonstration context tray.setup.json --read frames \
  --doc drawing=tray.svg --doc procedure=ws12.pdf --output context.json
```

`context.json` 包含说明、可以列举的内容、各帧的秒数，以及不接受其他内容的 `answer_schema`。把这个文件、帧和文档交给模型。回答中的一个步骤如下：

```json
{"id": "place-1", "text": "Puts the bracket into slot A.",
 "start_seconds": 2.0, "end_seconds": 3.0,
 "action": "place", "object": "P-101", "destination": "T-1/A", "parameters": [],
 "grounds": [{"text": "The robot may lift this much.", "document": "procedure",
   "quote": "Max payload 0.5 kg", "page": 1, "values": [{"value": 0.5, "unit": "kg"}]}],
 "sketch": {"frame_seconds": 2.5, "object_box": [0.1, 0.4, 0.2, 0.5],
   "destination_box": [0.4, 0.4, 0.5, 0.5], "arrow": {"from": [0.15, 0.45], "to": [0.45, 0.45]}},
 "confidence": null}
```

坐标是相对帧宽和帧高的比例。如果人的动作不属于作业卡的任何动作，`action` 为 null，并保留文字说明。

## 生成草稿 {#draft}

```bash
docsvg demonstration draft tray.setup.json --steps answer.json --read frames \
  --doc drawing=tray.svg --doc procedure=ws12.pdf \
  --planar plane.json --map maps/cell --clearance 0.05 --output draft
```

```text
drafted pick-1 (1-2 s, pick)
unconfirmed place-1 (2-3 s, place)
  number_mismatch: …
rejected place-2 (4-5 s, place)
  keepout: its sketch reaches the keepout area press
draft card: draft/card.json
1 drafted, 1 unconfirmed, 0 unmapped, 1 rejected. Nobody has reviewed this; the card does not run until a person approves it.
```

| 状态 | 含义 |
|---|---|
| `drafted` | 引用和数值都已找到，没有超出上限，草图也没有触及禁入区域。仍然只是提议 |
| `unconfirmed` | 有内容无法核实：引用不存在、数值不同、没有这些秒的帧、草图超出标定平面等。该步骤带着保持 `confirm-步骤` 写入卡片 |
| `unmapped` | 不是作业卡的动作，或列举了设置中没有的物品或位置。不写入卡片，留给人处理 |
| `rejected` | 超出上限，或草图触及禁入区域。附上原因后排除，草图也标为 rejected |

被排除步骤之后的所有步骤都会被 `gap-步骤` 拦住，因为缺了那一步可能就没有意义。没有 `--planar` 和 `--map` 时无法检查位置，所有抓取、放置和移动步骤都会被 `keepout-not-checked` 拦住。

所有步骤都成为草稿时退出码为 0，有步骤未能成为草稿时为 1；设置或回答被拒绝时为 3，例如回答针对的是另一份设置或录像。

## 由人审核 {#review}

| 文件 | 内容 |
|---|---|
| `card.json`、`card.spec.json` | 草稿卡片，以及可用下面的边车文件重新生成它的规格 |
| `sketches/步骤.json`、`.svg`、`.png` | 作为模型提议的草图、叠加在帧上的图，以及该帧 |
| `annotations/角色.json` | 按文档列出找到的引用和各步骤的位置，附录像秒数，等待[审核](annotations.md) |
| `report.json`、`report.md` | 每一步的结果和原因 |

在人批准这份内容之前，`docsvg workcard run` 会拒绝该卡片；带保持的步骤在解除保持之前不会执行。

```bash
docsvg workcard review draft/card.json submit --by alice
docsvg workcard review draft/card.json approve --by bob --doc drawing=tray.svg --doc procedure=ws12.pdf
docsvg workcard sign-off draft/card.json --role operator --by carol --hold confirm-place-1
```

模型弄错的地方，请直接修改卡片。草图可以用 [`docsvg sketch import`](action-sketches.md) 修改。

## 在 Rust 中使用 {#api}

```rust
use document_svg::demonstration::{Ground, Setting, draft};

let ground = Ground::open(calibration, map_folder, 0.05)?;
let made = draft(&Setting { setup: &setup, recording: &recording, ground: Some(&ground), /* … */ }, &answer)?;
for step in &made.report.steps {
    println!("{}: {}", step.id, step.status.name());
}
```

没有 MCP 工具。模式文件是 `schemas/demonstration-*-1.0.schema.json`。

## 尚未验证 {#unverified}

以上用合成的示范和编造的回答测试过，没有使用真实的录像、模型、相机或机器人。

- 模型划分步骤的粗细是否与作业卡的步骤相符。
- 人的动作是否符合这六种动作。不符合的留给人处理。
- 模型画的框与物品位置有多接近。

## 注意事项 {#pitfalls}

> [!WARNING]
> **drafted 不代表正确。** 它只表示引用存在于文档中，且没有超出列出的上限。这是否就是人所做的动作、是否应该这样做，由审核的人判断。

> [!WARNING]
> **草图被当作平放在标定平面上。** 高于平面的物体看起来会比实际离相机更远。请用 `--clearance` 留出余量，不要把 `clear` 当作碰撞检查。

> [!WARNING]
> **只检查列出的上限。** 作业标准中有、但设置里没有写的上限不会被发现。

> [!WARNING]
> **录像里有人。** 帧和 `sketches/` 中会留下面孔和工作场所。发送给模型或共享草稿之前，请先决定是否可以。

## 相关页面 {#related}

- [机器人作业卡](work-cards.md)：批准、签核和运行卡片。
- [动作草图](action-sketches.md)：草图与标定。
- [有据回答的验证](grounded-answers.md)：如何查找引用及其数值。
- [试验失败假设](failure-hypotheses.md)：之后机器人的运行失败时。
