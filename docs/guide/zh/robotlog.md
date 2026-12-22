# 把机器人录制放到平面图上

`docsvg robotlog` 不需要 ROS 就能读取 ROS 2 录制（MCAP）：把机器人的相机作为视频提供给按区间查看的模型，为每一帧附上机器人的位置，并把模型的发现变成平面图上的标注。

巡检结束后，模型可以查看相机录制并说出何时看到了什么。那是在哪里，也记录在同一个文件的机器人定位中。docsvg 把两者连接起来：模型只给出时间，位置来自记录的位姿和[经过标定的平面图](spatial.md)，从不向模型询问坐标。录制只被读取：不会发送到任何地方，不运行 ROS 节点，也不向机器人发出命令。

## 开始之前 {#before}

- 已安装 docsvg。参见[安装](installation.md)。
- MCAP 格式的录制，即 `ros2 bag record -s mcap` 写出的文件。SQLite 录制（`.db3`）请先用 `ros2 bag convert` 转换；整个文件被压缩的录制（`.mcap.zstd`）请先解压。
- 要放置发现：`docsvg spatial map` 为该楼层写出的文件夹、它所依据的图纸，以及在同一张地图中定位的录制。

## 读取录制 {#quick}

```bash
docsvg robotlog topics run.mcap
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose --metadata
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 1.5 --end 5 --fps 1 --output reads/1
```

`topics` 列出录制中的话题以及每个话题可以作为什么读取。`--metadata` 给出视频的长度、尺寸和帧率，有位置的帧的比例，以及要交给模型的 `video_id`。最后一条命令写出 [1.5, 5) 秒内每秒一帧：

```text
frame 1 at 1.400 s (-0.100 s from 1.500 s): at (2.472, -0.418) m, 30.0° in map
frame 2 at 2.400 s (-0.100 s from 2.500 s): at (2.905, -0.168) m, 30.0° in map
frame 3 at 4.600 s (+0.100 s from 4.500 s): at (3.858, 0.382) m, 30.0° in map, interpolated
no frame for 3.500 s: no frame was recorded within 0.5 s; the nearest is at 2.8 s
3 frame(s) into reads/1
```

`reads/1` 中有每一帧的 PNG 和 `read.json`。有某一秒没有帧时，退出状态为 1。同样的请求也可以用 `video_read_call` 所带的 JSON 给出：`--request request.json`，字段见[把 SVG 动效作为视频给模型看](video-read.md#read)。

## 能读取什么 {#types}

| 消息类型 | 用途 |
|---|---|
| `sensor_msgs/msg/CompressedImage`（JPEG、PNG） | `--camera` |
| `sensor_msgs/msg/Image`（`rgb8`、`bgr8`、`mono8`） | `--camera` |
| `geometry_msgs/msg/PoseWithCovarianceStamped` | `--pose` |
| `tf2_msgs/msg/TFMessage` | `--pose /tf`；`/tf_static` 总会读取 |
| `sensor_msgs/msg/LaserScan` | `--laser`，用于发现 |

其他类型、其他编码的图像（包括深度图）、文件中没有消息定义的话题以及 CDR 以外的编码都会被拒绝并说明原因。数据块可以是未压缩、LZ4 或 Zstandard，并会核对校验和。因断电而中断的录制会读到最后一条完整的记录，并附上说明。

## 从不编造帧 {#frames}

- **最近的已录制帧。** 秒数从相机的第一条消息算起。每个请求的秒都得到最近的消息，`offset_seconds` 总会说明相差多少。相差超过 `--max-frame-offset`（0.5 秒）的会连同原因列在 `missing` 中。所有秒都没有帧时，读取会被拒绝。
- **每帧只返回一次。** 请求的帧率高于相机录制的帧率时，每一帧返回一次并附上说明。
- **整像素。** `--crop` 以相机像素为单位，并扩展到整像素。`--size` 把画面放入其中而不拉伸。上限与 [`docsvg motion read`](video-read.md#limits) 相同。

## 时间与位置 {#time}

- **使用哪个时钟。** 每条消息都有传感器的时间戳和录制程序写下的时间。如果读取的所有话题都有时间戳，并且与录制程序的时钟相差不超过 2 秒，就使用时间戳；否则所有话题都使用录制程序的时钟，并附上说明。`--metadata` 显示每个话题的差值，也可以用 `--time stamp` 或 `--time log` 自行决定。这一选择是 `video_id` 的一部分。
- **位置。** 相隔不超过 `--max-pose-gap`（1 秒）的两个样本之间会插值，并标为 `interpolated`。否则使用最近的样本，前提是它的距离不超过该值的一半；再远则该帧没有位姿，原因写在 `pose_missing` 中。
- **协方差**取自最近的样本：xx、xy、yy 为 m²，yaw 为 rad²。录制中没有时（例如 `/tf`）为 `null`。
- **坐标变换。** 使用 `--pose /tf` 时，位置由 `--map-frame`（`map`）到 `--base-frame`（`base_link`）的变换链得出。

## 把发现放到平面图上 {#findings}

让模型按 `docsvg robotlog schema` 输出的形状（`schemas/robotlog-findings-1.0.schema.json`，可用于严格模式的结构化输出）给出发现。模型指出最能显示该发现的帧，而不是位置：

```json
{"schema": "document-svg/robotlog-findings", "schema_version": "1.0",
 "video_id": "docsvg-robot-cfb903584386f2703c6684bf", "revision": "cfb9…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "findings": [{"id": "pallet", "start_seconds": 2.2, "end_seconds": 2.8, "frame_seconds": 2.4,
   "text": "A pallet stands in the aisle.", "label": "obstacle", "image_x": null, "confidence": null}]}
```

```bash
docsvg robotlog findings run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --findings findings.json --read reads/1 --map maps/floor1 --drawing floor.svg --output notes.json
```

```text
placed pallet at map point [2.905256,-0.167949] (from the robot)
1 placed, 0 not. Every annotation needs a person's review.
```

`notes.json` 是图纸[标注](annotations.md)的附属文件：每条标注是一个点，`origin.type` 为 `ai`，审核状态为 `needs_review`，以录制和帧的 SHA-256 为证据；`body.value` 中有地图点、机器人的位姿和协方差，以及该处的平面图区域。

位置是**机器人所在的地方**，而不是它看到的东西所在的地方。给出激光和相机的水平视场角后，说明了自己在画面横向何处的发现（`image_x`，0 到 1）会放到激光在该方向碰到的点：

```bash
docsvg robotlog findings run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --laser /scan --camera-fov 70 --findings findings.json --read reads/1 \
  --map maps/floor1 --drawing floor.svg --output notes.json
```

相机在机器人上的位置来自录制中的坐标变换，或来自 `--camera-mount X,Y,YAW`（米和度）。`place_from` 为 `laser` 或 `robot`，没有使用激光时原因写在 `place` 中。

发现从不会被悄悄丢弃。无法放置的会连同文字和原因一起列出，退出状态为 1：

| 原因 | 含义 |
|---|---|
| `invalid`、`duplicate_id` | 没有文字或 ID、时间颠倒，或 ID 重复 |
| `outside_recording` | 结束时间晚于录制结束 |
| `not_shown` | 没有返回过 `frame_seconds` 处的帧，或该帧不在发现的时间范围内 |
| `no_pose` | 录制没有说明机器人在哪里 |
| `outside_drawing` | 位置不在图纸上 |

针对其他录制或其他版本的发现、由其他图纸制作的地图，以及与地图不同坐标系的位姿，会整体被拒绝。

## 在 Rust 中使用 {#api}

```rust
use document_svg::motion::video::{ReadRequest, VideoLimits};
use document_svg::robotlog::{Options, RobotLog};

let options = Options { pose: Some("/amcl_pose".into()), ..Options::new("/camera/image_raw/compressed") };
let mut log = RobotLog::open("run.mcap".as_ref(), &options)?;
let (request, _ignored) = ReadRequest::from_value(&serde_json::json!({
    "start_seconds": 1.5, "end_seconds": 5.0, "frames": {"fps": 1}
}))?;
let read = log.read(&request, &VideoLimits::default())?;
```

`annotate_findings` 与 `docsvg robotlog findings` 作用相同，`topics` 列出录制的话题。目前还没有对应的 MCP 工具。

## 未验证的内容 {#unverified}

以上内容用小型合成录制检查过，其中一部分由 MCAP 项目自己的库写出，没有使用机器人、ROS、API 密钥或网络。以下内容未验证：

- 真实机器人的录制，以及非常大的录制。
- 你的机器人上相机时钟与定位时钟是否一致。`--metadata` 只把它们各自与录制程序的时钟比较。
- 提供方服务器端的 `video_read` 如何处理这类视频。
- 模型给出的 `image_x` 与它所见之物有多吻合。镜头畸变不做校正。

## 常见陷阱 {#pitfalls}

> [!WARNING]
> **点的准确程度取决于定位。** 迷失的机器人会自信地记录错误的位姿。根据发现采取行动之前，请查看协方差和前后的帧。

> [!WARNING]
> **录制程序的时钟会掩盖延迟。** 不使用时间戳时，花了 300 毫秒才到达的图像会与 300 毫秒之后的位置匹配。以 1 m/s 行驶时就是 30 厘米。

> [!WARNING]
> **激光只能看到一个高度。** 它碰到的是该方向上位于扫描仪高度的物体，可能是托盘后面的墙，也可能是前面的桌腿。

> [!WARNING]
> **录制中会有人和场所。** docsvg 不发送任何内容，但当你的应用把 `reads/` 中的帧放进对模型的请求时，它们就会离开你的电脑。

## 相关页面 {#related}

- [试验失败假设](failure-hypotheses.md)：在仿真中试验录制的运行为何失败。
- [根据机器人巡检提出地图更新](map-updates.md)：激光确认的差异，以及新地图的提案。
- [从平面图到机器人地图](spatial.md)：放置发现所用的标定和地图。
- [把 SVG 动效作为视频给模型看](video-read.md)：用 SVG 回答同样的读取请求。
- [锚点与标注](annotations.md)：标注契约和审核。
- [命令行](cli.md)：所有 `docsvg` 命令。
