# SVG 素材动效

docsvg 为静态 SVG 添加可编辑的动效：自行组装的标志、带有待机/成功/失败三种状态的图标、从侧面滑入的字幕条。

动效写在独立的 JSON 文件里，绑定到 SVG 的元素 ID。给 SVG 换色或替换文字后，动效照样生效；重命名或替换部件后，`docsvg motion validate` 会列出不再能解析的绑定。每次导出一个状态：面向网页的动画 SVG，或面向应用和游戏的 Lottie。docsvg 绘制的每一帧都来自浏览器播放时的同一套时间求值。

## 开始之前 {#before}

- 已安装 docsvg。见[安装](installation.md)。
- 一个静态 SVG，要动的部件带有 ID，例如 `<g id="mark">`。需要单独运动的部件请各自放进一个组。
- 手写或让模型编写时使用的 schema：`docsvg motion schema` 会输出 `schemas/motion-1.0.schema.json`。

## 让标志动起来 {#quick}

仓库的 fixture 中有标志、图标和日文字幕条及其动效（`tests/fixtures/motion/`）：

```bash
docsvg motion validate logo.svg logo.motion.json
docsvg motion frames logo.svg logo.motion.json --output frames --at 0,0.5,1,2
docsvg motion export logo.svg logo.motion.json --output logo-animated.svg
docsvg motion export logo.svg logo.motion.json --output logo.json --format lottie --state idle
```

动效文档在 `bindings` 中列出素材的 ID，并在 `states` 中让它们运动：

```json
{
  "motion": "1.0",
  "timeBase": "seconds",
  "units": {"time": "s", "length": "user", "angle": "deg"},
  "fps": 30,
  "bindings": {"mark": {"origin": [60, 60]}, "word": {}},
  "initial": "assemble",
  "states": {
    "assemble": {"duration": 2, "next": "idle", "tracks": [
      {"target": "mark", "property": "scale", "keyframes": [
        {"time": 0, "value": 0, "easing": "ease-out"}, {"time": 1, "value": 1}]},
      {"target": "word", "property": "opacity", "keyframes": [
        {"time": 0.5, "value": 0}, {"time": 1.5, "value": 1}]}
    ]},
    "idle": {"duration": 2, "loop": true, "tracks": [
      {"target": "mark", "property": "rotate", "keyframes": [
        {"time": 0, "value": 0, "easing": "ease-in-out"}, {"time": 1, "value": 10, "easing": "ease-in-out"}, {"time": 2, "value": 0}]}
    ]}
  }
}
```

## 素材、动效与应用状态 {#format}

三者分开保存：

| 部分 | 位置 | 内容 |
|---|---|---|
| 素材 | SVG | 形状、颜色和文字。不执行任何代码：脚本和事件处理器会被报告，并且不进入任何导出。 |
| 动效 | `bindings` 与 `tracks` | 哪个元素（按 ID）绕哪个点、以哪些关键帧和缓动运动。 |
| 应用状态 | `states`、`initial`、`transitions` | `idle`、`success`、`error` 等命名片段，以及哪个宿主事件从一个状态转到另一个。 |

一条轨道驱动一个绑定元素的一个属性：

| 属性 | 值 | 单位 |
|---|---|---|
| `translate` | `[x, y]` | 元素自身 `transform` 内侧的用户单位 |
| `rotate` | 数字 | 度；正值在屏幕上顺时针 |
| `scale` | 数字或 `[x, y]` | 倍数；1 为原样 |
| `opacity` | 数字 | 0（透明）到 1；替换元素自身的 opacity |

旋转和缩放以绑定的 `origin` 为中心：用元素内侧单位写 `[x, y]`，或用 `center` 表示其绘制范围的中心。关键帧上的 `easing` 表示到下一个关键帧的运动方式：`linear`（默认）、`ease`、`ease-in`、`ease-out`、`ease-in-out`、`hold`，或四个数都在 0 到 1 之间的 `{"cubicBezier": [x1, y1, x2, y2]}`。形状变形、骨骼和特效不属于 1.0 版。

## 时间与边界 {#timing}

为了让某一秒的帧在任何地方都相同，所有规则都写明：

- 时间是从状态开始算起的秒数。关键帧时间从 0 到状态的 `duration`，且严格递增。
- 恰好在关键帧时刻，显示该关键帧的值。`hold` 关键帧保持其值直到下一个关键帧的时刻，然后跳变。
- 第一个关键帧之前保持第一个值；最后一个之后保持最后一个值。
- 不循环的状态从 `duration` 起保持结束时的值。有 `next` 时，结束后播放器转入该状态。
- `"loop": true` 的状态在第 `t` 秒显示 `t` 对时长取余时的画面，因此恰好在时长处重新显示开头。

不依赖挂钟时间，也不依赖随机数：同样的文档、素材和秒数总是得到同样的帧。

## 应用状态与宿主事件 {#states}

素材不监听点击。宿主（网页、应用、游戏）传入事件，由 `transitions` 决定去向；`"from": "*"` 匹配任何状态。

```json
"transitions": [
  {"from": "idle", "event": "succeed", "to": "success"},
  {"from": "*", "event": "reset", "to": "idle"}
]
```

在 Rust 中由 `Player` 执行：`send("succeed")` 切换状态并从 0 秒开始，`advance(秒)` 推进时间并跟随 `next`，`sample()` 返回所有绑定元素的位置。

## 速度、幅度、颜色与文字 {#edit}

这些修改都保留绑定，修改后动效照样生效：

```bash
docsvg motion export caption.svg caption.motion.json --output caption-fast.svg \
  --speed 2 --amplitude 0.5 --recolor "#14213d=#7b1e3c" --text name="佐藤 太郎"
```

- `--speed 2` 以两倍速播放：所有时长和关键帧时间减半。
- `--amplitude 0.5` 运动幅度减半：平移和旋转减半，缩放离 1 的距离减半。opacity 不变。
- `--recolor 原=新` 修改属性、style 属性和样式表中等于 `原` 的填充、描边、渐变停止色和 flood 颜色。
- `--text ID=文字` 替换文本元素的文字；ID 和属性保留。

Rust 中对应 `Motion::set_speed`、`Motion::set_amplitude`、`recolor` 和 `replace_text`。素材中部件的 ID 改变时，用 `Motion::rename_target` 迁移绑定。

## 帧与预览 {#frames}

`docsvg motion frames` 每个时刻写一张 PNG，素材未绘制之处为透明。不加 `--at` 时，每 `1/fps` 秒绘制一帧直到结束（循环状态不包含结束时刻，因为它与开头相同）。

帧由导出写出的同一个动画 SVG 绘制，使用 `docsvg media` 和 `docsvg check --at` 的求值器。播放该 SVG 的浏览器与 docsvg 绘制的帧以相同的边界规则和缓动曲线读取同样的关键帧，因此预览与渲染帧一致。帧使用绘制所在机器上安装的字体：要绘制日文或中文，请安装 CJK 字体（例如 Noto Sans CJK）。

### 为编辑或审阅生成帧索引 {#frame-index}

`docsvg motion frames caption.svg caption.motion.json --output review --at 0.4001,0.4002,1 --index`

请使用新目录或空目录。仅当所有 PNG 写入成功后，`--index` 才会生成 `frames.index.json`（架构 `document-svg/motion-frame-index`，版本 `1.0`）。中断时可能留下部分 PNG，请换用空目录重试。即使不加此选项，也不会覆盖已有索引目录中的帧。

文件名中的秒数已舍入。请使用每帧的 `sequence`（从 1 开始）、`seconds`（秒数）、`png`（相对路径）和 `sha256`（文件哈希）。`--at` 保留指定顺序和重复时刻。否则使用动作文件的帧率，或通过 `--fps 24` 覆盖（与 `--at` 互斥）。这些是编辑后状态的采样时刻，不是视频的 PTS 或显示区间。索引还包括两个输入文件的哈希、状态、循环、画布、包含替换文本的渲染设置和说明。共享前请检查内容。不会编码视频或上传文件。

索引格式见 `schemas/motion-frame-index-1.0.schema.json`（`docsvg motion schema --frame-index`）。`seconds` 以能精确读回绘制时刻的最短十进制写出，把该值传给 `--at` 会得到相同的 PNG；`--fps 3` 的第 2 帧文件名显示 `0.333s`，索引中为 `0.3333333333333333`。`sampling` 在等间隔时为 `{"mode":"fps","fps":…,"source":"motion"|"override"}`，使用 `--at` 时为 `{"mode":"explicit"}`，不会从显式时刻推断帧率或视频长度。`generator` 记录绘制所用的 docsvg 版本（像素也会因已安装的字体而变化），`edit_notes` 记录每项编辑的结果，例如替换了多少处颜色。不加 `--index` 时，PNG 文件名、像素和输出均不变。

### 对照帧索引检查意见 {#review}

用上面的索引生成模板。将以下对象放进空的 `observations` 数组，再运行第二条命令。

```bash
docsvg motion review caption.svg caption.motion.json review/frames.index.json --template > notes.json
docsvg motion review caption.svg caption.motion.json review/frames.index.json notes.json
```

```json
{"start_seconds":0.4001,"end_seconds":0.4002,"element_id":"label","evidence":"姓名超出底板","review_state":"pending"}
```

区间包含起点，不包含终点，因此示例只匹配第 1 帧。保留顺序与重复项，不推算最近帧、循环或帧率。匹配仅表示源 SVG 有唯一受支持的 ID 且区间内有采样，不保证可见。缺失、重复、未知的 ID，定义内的元素或无采样的区间均标记为 `unresolved`。索引、SVG 或动作文件字节改变会返回 `stale`，不建立关联。两种情况均以 1 退出。

仅支持 `index_sample_seconds`，不接受视频 PTS。SHA-256 用来比对版本，不验证真实性或 PNG、视频内容，也不打开索引中的路径。意见（1–128 条，文件不超过 1 MiB）与可选的 `suggested_edit` 文本分开。`review_state` 可为 `pending`、`accepted` 或 `rejected`，均不会应用修改。仅在本地向标准输出写入 JSON。

#### 看视频时记下的意见 {#review-video}

看着编码后的视频记下的时间是视频时间。把意见区间的两端换成视频在该时刻显示的那一帧对应的索引样本，再按上文核对。若视频是把索引中的 PNG 按索引顺序以固定帧率编码而成，第 *k* 帧从第 *k* 个样本的 `seconds` 开始显示。CI 中的 `motion-mp4.yml` 用一个合成的 MP4 检查这一点（`scripts/check-motion-mp4.py`，需要 ffmpeg 和 ffprobe；docsvg 本身不需要）：每帧的显示时间等于其样本的 `seconds` 并与该 PNG 像素相同；针对 `label` 的 0.45 至 0.7 秒的意见关联到样本 5 至 7；拼错的 ID 保持 `unresolved`；素材换版后为 `stale`。经过变速、剪辑或以其他帧率编码的视频会破坏这一对应关系，docsvg 不会读取视频去发现这一点。

## 导出：动画 SVG 与 Lottie {#export}

每次导出一个状态，并报告移动了什么、丢弃了什么、哪些以不同方式绘制。两者都不声称完整再现。

| 效果 | 动画 SVG（SMIL） | Lottie JSON |
|---|---|---|
| 平移、旋转、缩放、opacity | 支持，写成 `<animateTransform additive="sum">` 和 `<animate>` | 支持：每个运动部件一个空图层承载运动，opacity 位于其形状图层上 |
| 缓动与 `hold` | `keySplines`；hold 是零长度的跳变 | 贝塞尔入/出手柄；hold 关键帧 |
| 文字 | 保持为文字，用观看端的字体绘制 | 用导出机器上的字体转为轮廓；不再是可编辑文字 |
| 渐变 | 保留 | 取各停止色的平均，变为单色（会报告） |
| `clip-path` | 保留 | 一层，转为蒙版。设在运动部件外侧的裁剪在 Lottie 中会随之移动（会报告） |
| 蒙版、滤镜、混合模式、图像 | 保留 | 省略（会报告） |
| 素材原有的 CSS `@keyframes` | 与动效并行继续播放 | 省略 |
| 脚本和事件处理器 | 省略 | 省略 |
| 应用状态 | 每个文件一个状态 | 每个文件一个状态；没有状态机 |
| 循环 | `repeatCount="indefinite"` | 播放器设置；文件中没有循环标志 |

输出名为 `.json` 时选择 Lottie，也可用 `--format` 明确指定。不提供视频输出：请绘制帧后用自己的工具编码。

## 播放环境 {#support}

| 目标 | 动画 SVG | Lottie |
|---|---|---|
| Chrome、Edge、Firefox、Safari（桌面与移动） | 在 `<img>`、`<object>` 和内联 SVG 中播放 | 使用 lottie-web 或 dotLottie 播放器 |
| iOS 与 Android 应用 | 原生图片视图不播放；请用 Web 视图 | lottie-ios、lottie-android |
| 游戏与原生引擎 | 很少支持 | Skottie（Skia）、rlottie 和引擎插件 |
| 直播叠加层（OBS 浏览器源） | 播放 | 通过网页播放器页面 |
| PNG、PDF 和 Office 副本 | 仅第一个瞬间的静态画面 | 不读取 |

浏览器和 Lottie 播放器实时播放。docsvg 自身的帧绘制在 CPU 上进行，用于预览、检查和视频流水线，不是实时播放器。

## 限制 {#limits}

每次调用都有上限：状态最长 600 秒，每次调用最多 120 fps、3,600 帧，4,096 条轨道和 100,000 个关键帧，帧每边最多 8,192 像素、共 1,670 万像素，每帧约 512 MiB，素材最大 32 MiB，动效文件最大 4 MiB，导出最大 64 MiB。在 Rust 中由 `Limits` 设置；从另一线程设置的 `Cancel` 标志会在下一帧之前停止 `render_frames`。

## 由模型生成的动效 {#adapters}

根据提示词生成动效、制作目标视频或用可微渲染拟合形状，都在 docsvg 之外、`MotionAdapter` 接口之后进行。核心只负责检查：`adapter::propose` 把适配器的返回解析为动效文档并对照素材验证，因此绑定了不存在的 ID、超出限制或不是 JSON 的提案会被报告，而不会被播放。它还统计绑定、轨道、关键帧和字节数，便于比较适配器；时间由宿主测量。

`FakeAdapter` 不用模型，根据提示词中的关键词作答，使 CI 能离线跑通全流程：

```bash
docsvg motion draft icon.svg --prompt "bounce on success" --state success --duration 0.8 --id check --output draft.json
docsvg motion validate icon.svg draft.json
```

## 从 Rust 和 MCP 使用 {#api}

```rust
use document_svg::motion::{self, Cancel, FrameOptions, Limits, Motion};

let asset = std::fs::read_to_string("logo.svg")?;
let motion = Motion::from_json(&std::fs::read_to_string("logo.motion.json")?)?;
let report = motion::validate(&motion, &asset, &Limits::default());
assert!(report.ok(), "{}", report.summary());
let at_one = motion::sample(&motion, None, 1.0)?;
let svg = motion::export_svg(&motion, &asset, Some("idle"), &Limits::default())?;
let lottie = motion::export_lottie(&motion, &asset, None, &Limits::default())?;
motion::render_frames(&motion, &asset, &FrameOptions::default(), &Limits::default(),
    &Cancel::new(), |frame| { std::fs::write(format!("f{}.png", frame.index), &frame.png).ok(); Ok(()) })?;
```

通过 MCP，`animate_svg` 工具接受 `action`（`validate`、`sample`、`frames` 或 `export`）、素材的 `svg` 或 `path`、动效的 `motion` 或 `motion_path`，以及同样的速度、幅度、换色和文字修改。它不向磁盘写入任何内容：导出以文本返回。

要让模型自己选择秒数、帧率、尺寸和裁剪来查看动效，用 `docsvg motion read` 或 `read_motion_video` 工具把状态作为视频读取：参见[把 SVG 动效作为视频给模型看](video-read.md)。

## 常见问题 {#pitfalls}

> [!WARNING]
> **保持 ID 稳定。** 动效按 ID 查找部件。每次导出都重新命名 ID 的设计工具会破坏所有绑定；`docsvg motion validate` 会逐一列出并给出最接近的 ID。

> [!WARNING]
> **文字的 origin 请写成数字。** `"origin": "center"` 是在绘制出的素材上测量的，文字取决于当前字体。写数字则在任何地方都绕同一点旋转。

> [!WARNING]
> **Lottie 只是子集。** 每次导出 Lottie 都请阅读 `dropped` 行，并与绘制的帧对比后再发布。

> [!WARNING]
> **不接受超出范围的曲线。** SMIL 的 `keySplines` 不能超出 0 到 1，因此 back-out 回弹之类的 `cubicBezier` 会验证失败；请改为添加一个越过目标的关键帧。

## 相关页面 {#related}

- [让动效贴近参考视频](motion-fit.md)：把模型提出的关键帧与视频比较并修正。
- [把 SVG 动效作为视频给模型看](video-read.md)：不编码视频，把状态作为视频让模型读取。
- [面向 AI 提示词的 SVG](ai.md#code-media)：用 `docsvg media` 和 `check --at` 回放已经会动的 SVG。
- [命令行](cli.md#ai)：面向智能体的全部命令。
- [在网页中使用 SVG](web.md)：在页面中安全显示 SVG。
- [Rust](rust.md)：包含 `motion` 模块的库。
