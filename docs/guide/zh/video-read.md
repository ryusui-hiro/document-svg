# 把 SVG 动效作为视频给模型看

`docsvg motion read` 用会动的 SVG 回答读视频的模型提出的请求（区间、帧率、尺寸、裁剪）：每一帧都在它自己的时刻精确绘制，并返回区间内的声音，不编码任何视频。

在应用一侧读视频的模型（例如以 `"execution": "client"` 使用 GPT-6.3 Astra 的 `video_read`）会自己选择看哪几秒、看多细，并在觉得有问题的地方用更高的帧率再看一遍。docsvg 能像浏览器那样绘制任意一秒，所以 SVG 本身就可以充当这个视频：带[动效文档](motion.md)的静态 SVG，或以代码形式自带动画和声音的 SVG（SMIL、CSS 动画、含 `<cosine>` 与 `<band>` 的 `<audio>`）。模型带时间的发现会作为[标注](annotations.md)交给人审核。

## 开始之前 {#before}

- 已安装 docsvg。参见[安装](installation.md)。
- 一个会动的 SVG：带动效文档的静态 SVG，或自带动画或代码音频的 SVG。
- 要与模型交互，需要你自己调用 Responses API 的应用和[函数工具桥接](responses-api.md)。docsvg 从不调用模型，也不保存密钥。

## 把标志作为视频读取 {#quick}

仓库的测试素材里有一个标志及其动效（`tests/fixtures/motion/`）：

```bash
docsvg motion read logo.svg logo.motion.json --metadata
docsvg motion read logo.svg logo.motion.json --start 0.5 --end 1.5 --fps 4 --output read-1
docsvg motion read logo.svg logo.motion.json --start 0.5 --end 1.0 --fps 10 \
  --crop 80,40,160,80 --size 640x320 --output read-2
```

```text
logo.svg: video docsvg-03163198115f025f3abd6092 of 2 s, 240 × 120 source pixels, 10 fps (frames), no sound
logo.svg: 4 frame(s) of [0.5, 1.5) s into read-1
```

`read-1` 中有 `frame-0001-0.500s.png` 到 `frame-0004-1.250s.png`，以及记录返回内容的 `read.json`。同样的请求也可以用 `video_read_call` 携带的 JSON 形式给出：`--request request.json`，其中写 `start_seconds`、`end_seconds`、`frames`（`fps`、`size`、`crop`）、`audio` 和 `video_id`。

## 元数据 {#metadata}

`--metadata`（加 `--json` 输出 JSON）是读取方首先要的信息：

| 字段 | 含义 |
|---|---|
| `video_id` | `docsvg-` 加 `revision` 的前 24 位十六进制。把它交给模型。SVG、动效或状态一变就是新的 id |
| `revision` | 由素材的 SHA-256、动效的 SHA-256 和状态合成的 SHA-256 |
| `duration_seconds` | 动效状态的 `duration`；对 SVG，是有限的动画、字幕和声音中最后一个结束的时刻 |
| `width`、`height` | 源像素：`docsvg motion frames` 不加 `--width` 时绘制的尺寸 |
| `source_fps` | 动效的 `fps`；SVG 的时间轴是 `continuous`（任意一秒都能绘制），报告 30 |
| `loop`、`loops_forever` | 循环的状态是一个周期。永远重复的动画算一个周期，视频就是这个范围 |
| `has_audio`、`audio` | SVG 是否以代码形式带声音，及其采样率和长度 |
| `coordinates` | `source pixel`、`top-left`、根元素的 `viewBox`，以及从用户单位到源像素的映射 `user_to_source` |
| `limits` | 一次读取的上限 |

## 区间、帧、裁剪和尺寸 {#read}

- **时间。** 区间是从状态或文档时间轴开头算起的秒数 `[start, end)`：终点从不绘制。帧位于 `start + i / fps`（舍入到微秒），只取早于 `end` 的；第一帧总在 `start`，`timestamp_seconds` 严格递增。
- **与 `motion frames` 相同的像素。** 以源尺寸、或以与源相同宽高比的宽度绘制的整帧，与同一秒的 `docsvg motion frames --at` 逐字节相同：同样的动画 SVG、同样的时间轴求值、同样的渲染器。
- **裁剪。** `frames.crop` 是以左上角为原点的源像素矩形，写作 `{x, y, width, height}` 或 `[x, y, width, height]`。必须位于源之内，不会被截取到范围内。
- **尺寸。** `frames.size` 是 PNG 的尺寸：`{width, height}`（可省略其一，另一边按裁剪的宽高比决定）、`[width, height]` 或 `"768x432"`。宽高比与裁剪不同时，裁剪不拉伸地放进画面内，其余部分保持透明；记录中的 `render.content_box` 说明放在哪里，`render.scale` 说明一个源像素变成多少帧像素。
- **长度。** 超出 `duration_seconds` 的读取会被拒绝，不会回绕：对循环状态，`t = duration` 显示的就是 `t = 0`，这正是终点不包含在内的原因。

## 声音 {#sound}

SVG 以代码形式带声音时，区间内的声音以 `audio.wav`（单声道、16 位、SVG 的采样率）返回。解码方式与 `docsvg media --wav` 相同，不运行文件的脚本；第一个采样位于最接近 `start_seconds` 的采样，时长为 `end - start`。声音结束后以静音补足（`silent_padding_samples`）。短于 12.5 ms 的区间不返回声音，并附说明。`--no-audio`（或 `"audio": false`）不返回声音。

## 上限 {#limits}

| 每次读取 | 上限 |
|---|---|
| 帧数 | 64 |
| 帧率 | 60 |
| 一帧的边长 | 4,096 像素 |
| 一帧 | 8,294,400 像素（3840 × 2160） |
| 所有帧合计 | 33,177,600 像素 |
| 声音 | 60 秒 |

超过上限的读取会附理由拒绝，且不写入任何内容：绝不会擅自缩小、缩短或抽帧。动效的上限（素材和动效的大小、每帧内存）同样适用。动效素材中的脚本和事件处理器会被去掉，SVG 中的 `<script>` 从不运行，渲染器拒绝的 SVG（事件属性、外部引用）会被拒绝，既不获取也不运行。

## 记录与版本 {#record}

`read.json` 记录一次读取返回了什么，不含任何日期时间，所以同样的素材和请求得到同样的字节：

- `video_id`、`revision` 和 `source`（`asset_sha256`、`motion_sha256`、`state`）：读取的确切字节；
- `request`：所请求的区间、`fps`、`size`、`crop` 和 `audio`；
- `render`：源尺寸、帧尺寸、裁剪、`content_box`、`scale`、透明背景，以及带 docsvg 版本的渲染器；
- `frames`：每个 PNG 的 `sequence`、`timestamp_seconds` 和 SHA-256；
- `audio`：`start_seconds`、`end_seconds`、`rate`、`samples`、`silent_padding_samples` 和 WAV 的 SHA-256；
- `notes`：未遵循或被去掉的内容。

`video_id` 与素材当前 id 不同的请求会被拒绝：给出该 id 之后 SVG、动效或状态已经变了。

## 把带时间的发现保存为标注 {#findings}

让模型按 `schemas/motion-video-findings-1.0.schema.json` 报告所见（所有字段都必填，可选的写 `null`，因此可直接用于 strict 模式的结构化输出），然后保存：

```bash
docsvg motion findings logo.svg logo.motion.json --findings findings.json \
  --read read-1 --read read-2 --output annotations.json
```

```json
{"schema": "document-svg/motion-video-findings", "schema_version": "1.0",
 "video_id": "docsvg-03163198115f025f3abd6092", "revision": "0316…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "findings": [{"id": "fade", "start_seconds": 0.6, "end_seconds": 0.8,
   "text": "标记长大之前文字条就出现了。",
   "label": "timing", "element_id": "word", "confidence": null}]}
```

- 每条保留的发现成为一条标注：唯一的选择器是模型自己秒数的 `TimeRangeSelector`，`origin.type` 为 `ai`，审核状态为 `needs_review`。其证据列出落在 `[start, end)` 中的已返回帧和声音及其 SHA-256。
- 没有任何已返回帧或声音落入的发现以 `not_shown` 丢弃；超出结尾的以 `outside_video` 丢弃；为空或起止颠倒的以 `invalid` 丢弃。时间绝不会被移到最近的帧。
- `video_id` 或 `revision` 与素材当前不同的发现为 `stale`：不写入任何内容，退出状态为 1。`--into SIDECAR` 只在旁注文件属于同一版本时才把标注加进去。

## 从 Responses API 使用 {#bridge}

[函数工具桥接](responses-api.md)会回答 `video_read_call` 项：

```python
video = ask({"op": "video", "path": "logo.svg", "motion_path": "logo.motion.json"})["video"]
# 把 video["video_id"] 和元数据交给模型；然后对每个回答：
answer = ask({"op": "call", "items": output})
conversation += answer["input"]          # video_read_call_output 和 video_metadata_call_output 项
records += answer.get("video_records", [])
```

用 `docsvg mcp --transport responses --send-images` 启动，才会发送帧；加 `--send-audio`，才会发送声音。不加时它们和其他工具一样留在本地，输出是一行说明。

回答采用 OpenAI 指南中的形状：`output.frames` 列出 `timestamp_seconds` 和 `image_url`（PNG 数据 URL），`output.audio` 含 `start_seconds` 和 `audio_url`（WAV 数据 URL）。调用中的 `modalities` 决定返回哪一种。无法读取时仍为 `completed`，以字符串给出原因。对 `video_metadata_call`，返回时长、大小、帧率以及是否有声音。指向桥接未登记的 `video_id` 的 `video_read_call` 会列在 `ignored` 中，交给你的应用处理。使用 `--call-log` 时，超时后重发的调用从日志回答，不会重新绘制。`video_records` 保存每次读取的记录，供 `docsvg motion findings` 使用。

## 从 Rust 和 MCP 使用 {#api}

```rust
use document_svg::motion::{Cancel, Limits};
use document_svg::motion::video::{ReadRequest, VideoLimits, VideoSource};

let source = VideoSource::open(&svg_bytes, Some(&motion_bytes), None, &Limits::default())?;
let metadata = source.metadata(&VideoLimits::default());
let (request, _ignored) = ReadRequest::from_value(&serde_json::json!({
    "start_seconds": 0.5, "end_seconds": 1.5, "frames": {"fps": 4, "size": "768x432"}
}))?;
let read = source.read(&request, &VideoLimits::default(), &Cancel::new())?;
```

`annotate_findings` 和 `merge_into` 完成与 `docsvg motion findings` 相同的事。在 MCP 中，只读工具 `read_motion_video` 接受 `path` 或 `svg`、`motion` 或 `motion_path`、`state`，以及 `action`：`metadata`、`read`（请求的各字段）或 `findings`（`findings` 加 `reads` 或 `read_paths`），不写入任何内容。能力表中它是 `video_read`。

## 尚未验证的内容 {#unverified}

本功能依据 `video_read` 的公开说明编写，并用按其形状编写的假调用验证，没有使用 API 密钥或网络。仓库中有一套工具，可用你自己的密钥在真实 API 上试验（[运行方法](https://github.com/ryusui-hiro/document-svg/blob/main/docs/LIVE_CONFORMANCE.md)）；目前还没有用密钥运行的记录：

- API 是否按指南所示发送和接受这些项。指南没有给出 `frames.crop` 的示例（docsvg 读取 `{x, y, width, height}` 和 `[x, y, width, height]`），也没有 `video_metadata_call` 项的示例（docsvg 读取 `call_id` 和 `video_id`）。
- 一次输出可包含的帧数。
- 读取方请求的最高帧率和最短区间，以及是否接受间隔不均匀的帧。
- 没有实际视频文件、只靠元数据描述的 `video_id` 是否被接受。
- 模型在发现中给出的时间与帧时间吻合到什么程度。

## 注意事项 {#pitfalls}

> [!WARNING]
> **帧由 docsvg 的时间轴绘制，而不是浏览器。**[时间轴](ai.md#code-media)不处理的内容（基于事件的开始、沿路径的 `animateMotion`、脚本）会写在说明中，并且不会出现在帧里。相信关于这些部分的发现之前，先读说明。

> [!WARNING]
> **发现只是提议。**它连同所依据的帧一起保存待审核，不会应用到 SVG 或动效上。在修改任何东西之前，先对照帧检查。

> [!WARNING]
> **背景噪声不是文件自己的。**`<band>` 噪声跟随各频带的电平，但不是文件脚本使用的未公开随机序列，因此与浏览器播放的声音逐采样不同。

> [!WARNING]
> **应用发送的内容会离开你的电脑。**只有当应用把帧和声音放进请求时，它们才会到达模型；先看桥接的 `report` 了解大小。

## 相关页面 {#related}

- [让动效贴近参考视频](motion-fit.md)：把模型提出的关键帧与视频比较并修正。
- [SVG 素材动效](motion.md)：动效文档、状态和 `docsvg motion frames`。
- [用于 AI 提示词的 SVG](ai.md#code-media)：以代码形式带动画和声音的 SVG，以及 `play_media`。
- [从 OpenAI Responses API 使用 docsvg 的工具](responses-api.md)：桥接、离开电脑的内容和调用日志。
- [锚点与标注](annotations.md)：标注契约、`TimeRangeSelector` 和审核。
- [把机器人录制放到平面图上](robotlog.md)：用机器人的相机录制回答同样的读取请求。
