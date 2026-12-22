# 根据机器人巡检提出地图更新

`docsvg robotlog deviations` 找出机器人周围环境与平面图的差异，`docsvg spatial update` 把经人接受的差异变成新 Nav2 地图的提案，并把每个变化的栅格与其依据对应起来。

平面图会过时：过道里放了托盘，门一直关着，柱子被拆除。把相机录制与图纸对照的模型可以说出什么不同、何时看到，但不会被问及位置。位置来自记录的位姿和激光，激光不能确认的就没有位置。不会向机器人发送任何内容：结果是与现有地图分开的一个文件夹。

## 开始之前 {#before}

- 一份[可以带位置读取的录制](robotlog.md)，其中有 `LaserScan` 话题，并且已知相机的水平视场角。
- [`docsvg spatial map`](spatial.md) 写出的文件夹，以及它所依据的图纸和规格文件。机器人须在同一张地图中定位。

## 找出差异 {#deviations}

```bash
docsvg robotlog schema --deviations > deviations.schema.json
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 0 --end 6 --fps 1 --output reads/1
docsvg robotlog deviations run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --laser /scan --camera-fov 60 --deviations deviations.json --read reads/1 \
  --map maps/floor1 --drawing floor.svg --output changes.json
```

把 `reads/1` 中的帧、图纸和模式交给模型。`deviations.json` 中的每个差异说明是什么、何时、看起来会持续多久，以及在帧中从哪里到哪里：

```json
{"id": "pallet", "kind": "obstacle", "persistence": "temporary",
 "start_seconds": 0.8, "end_seconds": 1.2, "frame_seconds": 1.0,
 "text": "A pallet stands in the aisle.",
 "image_left": 0.32, "image_right": 0.68, "confidence": null}
```

```text
located pallet (obstacle): 45 laser return(s) 2.00925 m from the camera
unlocated shelf (not_confirmed): no laser ray passes through an obstacle of the drawing there; walls are not taken off
1 located, 1 not. A person accepts or rejects each; docsvg spatial update makes a map proposal from the accepted ones.
```

| `kind` | 激光在以下情况确认它 |
|---|---|
| `obstacle` | 该方向上有三个或更多回波聚在地图标为空闲的地面上，且距离任何占用栅格超过 0.15 m。范围是包围它们的最小矩形，每边再扩大 0.1 m |
| `closed_door` | 三个或更多回波落在图纸的 `opening` 内。范围就是该开口 |
| `missing` | 三条或更多光线穿过图纸的 `obstacle` 并到达其后方，而来自它的回波更少。范围就是该障碍物 |

已定位的差异是带范围的[标注](annotations.md)，等待人工审核。其余的列为位置未确定（`unlocated`），附上文字和原因；它们不在 `changes.json` 中，无法进入地图，此时退出状态为 1。除 `not_confirmed` 外，原因与[发现](robotlog.md#findings)相同。

## 接受或拒绝 {#review}

```bash
docsvg manifest floor.svg --output anchors/floor
docsvg session open --manifest anchors/floor/manifest.json --session-id s-1 --level review \
  --annotations changes.json --output s-1.json
docsvg session replay s-1.json decisions.json --manifest anchors/floor/manifest.json --output s-1.json
```

`decisions.json` 包含[会话](sessions.md#open)的 `approve` 和 `reject` 命令，每条都写明由谁决定。接受之前也可以修改范围，例如扩大到整个托盘：地图使用审核之后图纸上的范围。

## 提出地图 {#update}

```bash
docsvg spatial update maps/floor1 --drawing floor.svg --spec floor.spec.json \
  --annotations s-1.json --expires 2026-12-24T18:00:00+09:00 --permanent door \
  --output maps/floor1-proposal
```

```text
pallet: pallet temporary keepout: 112 cell(s) open -> keepout
door: door-1 taken off the drawing: 64 cell(s) free -> occupied
column: column-1 taken off the drawing: 88 cell(s) occupied -> free
note: a proposal: the present map is as it was, and nothing was sent to a robot
note: a keepout does not end by itself: Nav2 knows no expiry. Build again with docsvg spatial map --as-of when it has passed
proposed: 264 cell(s) differ, 9 region(s) as before, in maps/floor1-proposal
```

| 接受的内容 | 变化 |
|---|---|
| `temporary` 的障碍物或关闭的门 | 规格文件中的禁行区（`temporary_keepouts`），到 `--expires` 为止。图纸不变 |
| `permanent` 的障碍物 | 在 `</svg>` 之前加入 `<polygon id="as-built-…">`，并为它添加障碍物规则 |
| `permanent` 的关闭的门 | 从图纸上去掉该开口，墙随之闭合 |
| `permanent` 的消失的障碍物 | 从图纸上去掉该障碍物 |
| `temporary` 的消失的障碍物 | 不变，仍留在地图上 |

`--temporary ID` 和 `--permanent ID` 优先于模型的回答；标为 `unclear` 的在你指定之前不会使用。图纸文件的其余部分逐字节保持不变。属于分组的元素、没有自己 ID 的元素或被其他地方引用的元素不会被去掉，DXF 也不会被编辑：这时该变更以 `applied: false` 列出，`by_hand` 说明原因，它不在新地图中，退出状态为 1。

## 阅读提案 {#proposal}

| 文件 | 内容 |
|---|---|
| `update.json` | 每个变更的依据和栅格，以及每个未使用的标注及其原因 |
| `spec.json`、`floor.revised.svg` | 新地图的规格文件，以及有变化时的图纸 |
| `map/` | 新地图，与 `docsvg spatial map` 一样生成并读回 |

每个变更都列出所依据的录制的 SHA-256 和秒数、视频帧和激光扫描，栅格写作从新图像顶部数起的 `[行, 首列, 末列]`：

```json
{"layer": "keepout_mask", "from": "open", "to": "keepout", "cells": 112,
 "runs": [[194, 119, 119], [195, 117, 120], …]}
```

如果有栅格的变化无法由已接受的差异解释、其他区域会改变、加入的元素不在接受时的位置，或者图纸、规格文件、标注不属于该地图，提案会被拒绝，文件夹中不留任何内容。模式为 `schemas/spatial-1.0.schema.json`。

## 禁行到期之后 {#expiry}

```bash
docsvg spatial map maps/floor1-proposal/floor.revised.svg --spec maps/floor1-proposal/spec.json \
  --as-of 2026-12-25T00:00:00+09:00 --output maps/floor1-next
```

`--as-of` 会去掉到那时已结束的临时禁行区。不指定时它们都在地图中，因此同样的文件总是得到同样的地图。

## 在 Rust 中使用 {#api}

```rust
use document_svg::spatial::update::{UpdateOptions, propose};

let options = UpdateOptions { expires: Some("2026-12-24T18:00:00+09:00".into()), ..Default::default() };
let update = propose(map, drawing, &spec, &document, &notes, &options, output)?;
for change in &update.changes {
    println!("{}: {:?}", change.annotation, change.changed);
}
```

`robotlog::locate_deviations` 与 `docsvg robotlog deviations` 作用相同。两者都没有对应的 MCP 工具。

## 未验证的内容 {#unverified}

以上内容用合成的巡检录制和编造的回答检查过，没有使用机器人、ROS 或模型。以下内容未验证：

- 模型能否仅凭录制区分临时与永久，以及它在帧中找出物体边缘的准确程度。
- 让模型查看长时间巡检的费用。
- 真实的激光和定位。0.15 m 的容差是固定的选择，不是测量结果。
- 在运行中的 Nav2 里加载新地图。

## 常见陷阱 {#pitfalls}

> [!WARNING]
> **激光只看到近侧。** 障碍物的范围是扫描碰到的部分，不含其纵深。接受之前请扩大到整个物体。

> [!WARNING]
> **Nav2 不知道期限。** 在加载不含它的地图之前，禁行区一直有效。到期后请重新生成。

> [!WARNING]
> **位姿偏移看起来像新的墙。** 定位偏差超过 0.15 m 的机器人会觉得到处都是障碍物。同一时刻沿墙出现多个差异，说明问题在定位，而不在地面。

> [!WARNING]
> **放开地面是风险更大的变更。** 去掉消失的障碍物后，机器人就可以驶入那里。激光只在一个高度上看穿了它，请到现场确认。

## 相关页面 {#related}

- [把机器人录制放到平面图上](robotlog.md)：读取录制并放置发现。
- [从平面图到机器人地图](spatial.md)：规格文件、地图及其检查。
- [标注会话](sessions.md)：谁接受了什么。
- [命令行](cli.md)：所有 `docsvg` 命令。
