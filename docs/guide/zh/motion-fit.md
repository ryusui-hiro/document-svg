# 让动效贴近参考视频

`docsvg motion fit` 让你手中 SVG 的[动效](motion.md)逐步贴近参考视频。模型提出关键帧，docsvg 按视频各帧的秒数绘制 SVG 并测量差异，再把差异最大的秒数交回模型。

想要"像这段视频那样动"，以前只能手写关键帧。这里只改变动作，图形保持不变。docsvg 不会从视频重建图形，不解码视频，也不调用模型。

## 开始之前 {#before}

- 一个静态 SVG，其中要动的部分带有 `id`。
- 从参考视频取出的 PNG 帧，与写明每帧秒数的 `frames.json` 放在同一文件夹。可以用 ffmpeg 等工具取出：

```bash
mkdir reference
ffmpeg -i walk.mp4 -vf fps=10 reference/f%03d.png
```

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 0.0, "file": "f001.png"},
            {"timestamp_seconds": 0.1, "file": "f002.png"}]}
```

`recording_sha256` 是视频文件的哈希。一次最多读取 512 帧。

## 第一轮 {#start}

```bash
docsvg motion fit round logo.svg --reference reference --output r0
docsvg motion fit context logo.svg r0/motion.json --reference reference \
  --previous r0 --output context.json
```

不提供动效时，从静止的动效开始，长度与参考视频相同（或用 `--duration` 指定）。已有动效时，写在 SVG 之后。把 `context.json` 和参考帧交给模型；其中的 `answer_schema` 只接受 SVG 中存在的元素：

```json
{"schema": "document-svg/motion-fit-answer", "schema_version": "1.0",
 "motion_sha256": "…", "revision": "…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "tracks": [{"target": "mark", "property": "translate", "keyframes": [
   {"time": 0, "value": [0, 0], "easing": "ease-in-out"},
   {"time": 1, "value": [80, 0], "easing": "linear"}]}],
 "observations": [{"element_id": "mark", "seconds": 0.5, "center": [0.375, 0.5]}]}
```

每条轨道会替换同一元素、同一属性的轨道；空轨道表示删除；未写的保持不变。

## 测量差异 {#round}

```bash
docsvg motion fit round logo.svg r0/motion.json --reference reference \
  --previous r0 --answer answer.json --output r1
```

```text
0.5 s: error 0.143, structure 0.857
0.6 s: error 0.121, structure 0.879
round 1: error 0.064 over 11 frame(s), best is round 1
```

| 文件 | 内容 |
|---|---|
| `motion.json` | 本轮的动效 |
| `fit.json` | 每一帧的差异、差异最大的秒数、历史和最佳轮次 |
| `drawn-0.500s.png` | 差异最大的某一秒的 SVG，与参考帧并排给模型看 |
| `annotations.json` | 以[标注](annotations.md)形式记录的差异最大的秒数，等待人工确认 |

参考帧不会被复制，记录中只有它们的秒数和哈希。

把新文件夹作为 `--previous`，重复 `context` 和 `round`。记录中的 `stop` 说明何时停止：平均误差达到 `--within`（0.02）时为 `within`，达到 `--max-rounds`（8）时为 `max_rounds`，连续三轮都没有超过最佳时为 `no_improvement`。最后一轮不一定最好，请使用最佳轮次的 `motion.json`。只有 `within` 时退出码为 0。

## 视频外观不同时 {#position}

`--by picture` 比较两张图的结构。颜色、背景或风格不同时，这个值没有多大意义。这时请用 `--by position`：误差是模型看到的各元素中心（`observations`）与 docsvg 绘制的中心之间的距离，以 SVG 对角线的比例表示。

```bash
docsvg motion fit round logo.svg --reference reference --by position \
  --start 2.4 --crop 0.25,0.25,0.5,0.5 --answer answer.json --output r1
```

`--start` 是视频中动作开始的秒数；`--crop` 是画面中显示该图形的部分，以相对帧宽和帧高的比例表示。看到的位置会带到下一轮。

## 在 Rust 中使用 {#api}

```rust
use document_svg::motion::fit::{Setting, fit};

let made = fit(&Setting { motion: &motion, reference: &recording, /* … */ }, Some(&answer), &cancel)?;
println!("{} {:?}", made.record.error, made.record.stop);
```

没有 MCP 工具。模式文件是 `schemas/motion-fit-answer-1.0.schema.json` 和 `schemas/motion-fit-1.0.schema.json`。

## 尚未验证 {#unverified}

以上用由已知关键帧绘制的参考和编造的回答测试过，没有使用真实的视频或模型。

- 模型能多准确地读出视频中的位置和秒数。
- 真实视频需要多少轮，费用是多少。

## 注意事项 {#pitfalls}

> [!WARNING]
> **误差小不代表动作相同。** 小部件移动时画面变化很小，而且两帧之间没有测量。动作快的地方请多取几帧，并亲眼查看结果。

> [!WARNING]
> **按位置比较时，docsvg 相信模型。** 视频中的位置是模型看到的。只比较中心，不比较旋转和缩放。

> [!WARNING]
> **参考视频可能属于他人。** 开始之前，请先确认是否可以使用，以及是否可以发送给模型。

## 相关页面 {#related}

- [SVG 素材动效](motion.md)：动效格式与导出。
- [把 SVG 动效作为视频给模型看](video-read.md)：让模型查看结果的任意一秒。
- [锚点与标注](annotations.md)：确认差异最大的秒数。
