# 从平面图到机器人地图

`docsvg spatial` 把经过标定的 SVG 或 DXF 平面图转换为 Nav2 占用栅格地图、禁行（keepout）过滤掩码和区域文件，单位为 map 坐标系中的米，并把写出的每个文件读回，使每个栅格都能追溯到它所来自的图纸元素。

墙、开口、地面、障碍物、禁行区和未知区、工作单元、停靠点和途经点，按元素 ID、SVG 分组或 DXF 图层从图纸中选出，从不按颜色判断。图纸只有经过你给出的标定才会变成米：用控制点拟合并给出残差，或使用图纸声明的单位加上明确的图纸比例。这里不运行 ROS、Nav2 或机器人：文件遵循 Nav2 map_server 的格式，加载、路径规划和行驶由你的机器人系统完成。

## 开始之前 {#before}

- 已安装 docsvg。参见[安装](installation.md)。
- 一张 SVG 或 DXF 平面图，其中墙、开口和区域是带 ID 的独立元素，位于有名称的 SVG 分组或 DXF 图层中。区域必须是闭合轮廓；墙也可以是给定厚度的线。要当作几何形状使用的文字须先转换为路径。
- 两个或更多已知图纸坐标和地图坐标（米）的点，例如现场测量的建筑角点；或者一张声明了单位（SVG 的 `width` 为 `mm`、`cm` 或 `in`；DXF 的 `$INSUNITS`）和比例（1:50、1:1 等）的图纸。

## 生成地图 {#quick}

```bash
# 从 1:50 平面图生成地图、禁行掩码、区域和清单
docsvg spatial map floor.svg --spec floor.spec.json --output maps/floor1

# 读回文件夹，并把每个文件与清单比较
docsvg spatial verify maps/floor1

# 地图上的点 (3.2, 1.5) 位于哪个栅格，哪些图纸元素标记了它
docsvg spatial locate maps/floor1 --point 3.2,1.5

# 若规划器的路径属于当前标定，则把它画回图纸
docsvg spatial overlay maps/floor1 --path plan.json --drawing floor.svg --output plan.svg
```

`map` 会输出标定、地图和每条检查结果：

```text
Source: floor-mm.svg (SVG), sha256 2f72f5fe…
Calibration floor1-2026-12: measured, 0.0500000000027 m per drawing unit, largest residual 0.000000566 m
Map: 309 x 280 cells at 0.05 m, origin (-2.55, -3.55) in frame map: 32626 free, 4636 occupied, 49258 unknown; 1296 keepout cells
Regions: 1 dock, 1 free, 1 keepout, 1 obstacle, 2 opening, 1 unknown, 2 wall, 1 waypoint, 1 work_cell; 1 drawn element(s) not selected by any rule
Wrote map.pgm (nav2-map-image)
Wrote map.yaml (nav2-map-yaml)
Wrote keepout_mask.pgm (nav2-keepout-mask-image)
Wrote keepout_mask.yaml (nav2-keepout-mask-yaml)
Wrote zones.json (zones)
Read back: 54 of 54 comparisons passed
Status: ok (not loaded in ROS or Nav2)
```

地图写出且按预期读回时退出状态为 0，被拒绝或读回不一致时为 1；两种情况下原因都在 `spatial.json` 中。`--json` 输出完整清单。AI 智能体可以使用 `docsvg mcp` 的 `spatial_map` 工具，Rust 程序可以使用 `document_svg::spatial`：

```rust
use std::path::Path;
use document_svg::spatial::{build, load_spec, verify, Status};

let spec = load_spec(Path::new("floor.spec.json"))?;
let manifest = build(Path::new("floor.svg"), &spec, Path::new("maps/floor1"))?;
assert_eq!(manifest.status, Status::Ok, "{:?}", manifest.reasons);
assert!(verify(Path::new("maps/floor1"))?.passed);
```

## 规格文件 {#spec}

规格文件是 JSON（`schema: document-svg/spatial-spec`，模式为 `schemas/spatial-1.0.schema.json`；`docsvg spatial schema` 可输出它）：

```json
{
  "schema": "document-svg/spatial-spec",
  "schema_version": "1.0",
  "frame_id": "map",
  "calibration": {
    "revision": "floor1-2026-12",
    "source_sha256": "2f72f5fe9a947525b92782a81d2c25e69d503cd670665070847e54d492acc918",
    "method": "control_points",
    "model": "similarity",
    "drawing_unit": "mm",
    "drawing_scale": 50,
    "max_residual_m": 0.01,
    "control_points": [
      {"id": "A", "drawing": [10, 170], "map": [2.0, -3.0]},
      {"id": "B", "drawing": [250, 170], "map": [12.392305, 3.0]},
      {"id": "C", "drawing": [250, 10], "map": [8.392305, 9.928203]},
      {"id": "D", "drawing": [10, 10], "map": [-2.0, 3.928203]}
    ]
  },
  "rules": [
    {"class": "free", "groups": ["floor"]},
    {"class": "wall", "ids": ["wall-outer"]},
    {"class": "wall", "ids": ["wall-inner"], "thickness_m": 0.1},
    {"class": "opening", "groups": ["openings"]},
    {"class": "obstacle", "id_prefixes": ["column-"]},
    {"class": "keepout", "id_prefixes": ["keepout-"]},
    {"class": "unknown", "ids": ["storage"]},
    {"class": "work_cell", "ids": ["cell-A"], "properties": {"height_m": 0.9}},
    {"class": "dock", "ids": ["dock-1"], "yaw_deg": 120},
    {"class": "waypoint", "id_prefixes": ["wp-"]}
  ],
  "map": {"resolution": 0.05, "padding_m": 0.5},
  "robot": {"name": "my-amr", "footprint_radius_m": 0.25}
}
```

规则按 `ids`、`id_prefixes`、`groups`（包围元素的 SVG 分组 ID）或 `layers`（DXF）选择元素。规则按顺序尝试，第一条匹配的规则起决定作用；被多条规则匹配的元素报告为 `rule-overlap`，没有匹配任何元素的规则报告为 `rule-unmatched`，没有被任何规则选中的图纸元素列在 `unassigned` 中，不进入地图。

| `class` | 画法 | 在地图上 |
|---|---|---|
| `free` | 闭合轮廓 | 可通行地面 |
| `unknown` | 闭合轮廓 | 未知（未测量、不可进入） |
| `wall` | 闭合轮廓，或带 `thickness_m` 的中心线 | 占用 |
| `opening` | 横跨墙的闭合轮廓（门） | 释放它完全覆盖的墙栅格 |
| `obstacle` | 闭合轮廓，或带 `thickness_m` 的中心线 | 占用，开口不会释放 |
| `keepout` | 闭合轮廓 | 不进入地图，进入禁行掩码 |
| `work_cell` | 闭合轮廓 | 不进入地图，与其 `properties` 一起写入 `zones.json` |
| `dock`、`waypoint` | 任意轮廓（取其中心）或一条线（取起点，朝向沿线） | 不进入地图，作为位姿写入 `zones.json` |

`map` 设置分辨率（每栅格米数，默认 0.05）、区域周围的留白（默认 0.5 m）、所有区域之外的状态（`outside`：`unknown` 或 `free`）、map_server 阈值（默认 `occupied_thresh` 0.65、`free_thresh` 0.196）以及 `negate`；`origin` 与 `size_m` 一起给出时，地图范围固定为它们。

`temporary_keepouts` 添加图纸上没有的禁行区，每个都有 `id`、以米为单位的地图坐标 `polygon` 和结束时间 `expires`。在该时间之后用 `--as-of TIME` 重新生成之前，它们都在掩码和 `zones.json` 中；[地图更新](map-updates.md)会写入它们。

## 标定与单位 {#calibration}

图纸坐标是应用所有 SVG 变换之后的 SVG 用户单位（根元素 `viewBox` 的单位，y 向下），或 DXF 图纸单位（y 向上）。地图坐标是 ROS REP 103 坐标系中的米：x 向前，y 向左，z 向上。默认不把任何长度当作米：用 px、pt 或无单位长度绘制的 SVG 没有物理尺寸，只能通过控制点测量。

| `method` | 需要 | 结果 |
|---|---|---|
| `control_points`，`model: similarity`（默认） | 2 个或更多点 | 旋转、单一比例和平移；SVG 向下的 y 转为向上。3 个或更多点时用残差衡量拟合（`measured`）；恰好 2 个点时拟合是精确的，并给出 `calibration-unverified` 警告 |
| `control_points`，`model: affine` | 3 个或更多不共线的点 | 为拉伸的扫描图分别求 x、y 比例和剪切；4 个或更多点时给出残差 |
| `declared` | 声明了单位的图纸、`drawing_scale`（1:N 中的 N）、`anchor`（一个图纸点及其地图位置）、`rotation_deg` | 不做任何测量，给出 `calibration-unverified` 警告 |

`spatial.json` 记录方法、双向变换（`frame.drawing_to_map`、`frame.map_to_drawing`：x' = a x + c y + e，y' = b x + d y + f）、每图纸单位的米数、旋转、每个控制点的拟合位置及其残差、RMS 和最大残差，以及图纸声明单位时拟合所对应的图纸比例。

## 区域如何变成栅格 {#raster}

地图是 map 坐标系中的栅格，yaw 为 0，原点对齐到分辨率网格。栅格 `[col, row]` 表示 `map.pgm` 中从左数的列和从上数的行；其中心为 x = origin_x + (col + 0.5) × resolution，y = origin_y + (height − row − 0.5) × resolution，因此图像最上面一行对应最大的 y。标记栅格有两条规则：

- **接触**（墙、障碍物、禁行区和未知区）：区域与之有任何重叠的所有栅格。比一个栅格还薄的墙也会封住它，禁行区也不会比画出的更小。
- **中心**（地面和开口）：中心位于区域内的栅格。一个区域的各个环按奇偶规则组合，所以内部的环是洞。

后面的优先：外部、地面、未知、开口、墙（除非开口完全覆盖了该栅格中的墙）、障碍物。门框处只被门部分覆盖的墙栅格保持占用。画门时请横跨整个墙厚，并在两侧墙面外稍微伸出一些。

| 状态 | 像素值（`negate: 0`） | map_server 读作 |
|---|---|---|
| 空闲 | 254 | 0 |
| 占用 | 0 | 100 |
| 未知 | 205 | -1 |

禁行区写入同一栅格上的 `keepout_mask.pgm`：内部为 0（读作 100，禁行），其他为 254（读作 0）。使用其他阈值时会选用别的灰度，使 map_server 仍按预期读回每种状态；这些值记录在 `raster.values` 中。

读回遵循 Nav2 Jazzy map_server（`nav2_map_server/src/map_io.cpp` 的 `loadMapFromFile`）的三值规则：像素 v 变为浮点数 v / 255（除非 `negate: 1`，否则为 1 − v / 255），≥ `occupied_thresh` 为占用，≤ `free_thresh` 为空闲，介于两者之间为未知，比较使用单精度 float。因此正好落在阈值上的灰度读作该阈值一侧的状态：`negate: 1`、`free_thresh` 0.2 时 51 为空闲。Humble 等较早版本的源码以双精度做严格比较（大于 `occupied_thresh` 为占用，小于 `free_thresh` 为空闲），在那里 51 读作未知。写出的灰度选用在 Jazzy 的 float 规则和 Humble 的双精度严格规则下都读作同一状态的值，所以未知写作两者都读作未知的 52。若在两种规则下都没有任何 8 位灰度能读作三种状态之一（例如 `negate: 1`、`free_thresh` 0.2、`occupied_thresh` 0.2000001，或 `free_thresh` 0，此时 Humble 不会把任何值读作空闲），则以 `out-of-range` 拒绝并指出是哪种状态，不写出任何文件。默认阈值下没有灰度落在阈值上，因此其输出不变。这一约定根据 Jazzy 和 Humble 的源码编写，没有运行 map_server 验证。

Jazzy 的规则不仅对照了源码，也对照了实际运行的程序。`scripts/record-nav2-jazzy-map-server.py` 让运行中的 Jazzy `map_server` 通过 `load_map` 服务，在 534 组阈值下（`negate` 的两个取值、默认值、上述边界情况，以及两个阈值都落在 k/255 上的情况）加载一张包含 0–255 全部灰度的 PGM。每个像素被读成的状态，连同容器镜像摘要和软件包版本（`ros-jazzy-nav2-map-server` 1.3.14），记录在 `tests/fixtures/spatial/nav2-jazzy-map-server.record.txt` 中。单元测试将读回规则和 `docsvg spatial map` 写出的灰度与该记录核对，工作流 `Nav2 map_server record` 会重新加载并与记录比较。该记录只覆盖 map_server 对图像的加载，不包括 Costmap2D、规划器、仿真和实体机器人。Humble 的规则仍然取自其源码。

## 文件与读回 {#outputs}

| 文件 | 内容 |
|---|---|
| `map.pgm`、`map.yaml` | 供 nav2_map_server 使用的占用栅格地图：8 位二进制 PGM 及其 YAML（`image`、`mode: trinary`、`resolution`、`origin [x, y, 0.0]`、`negate`、`occupied_thresh`、`free_thresh`） |
| `keepout_mask.pgm`、`keepout_mask.yaml` | Nav2 禁行过滤掩码，仅在有禁行区时写出 |
| `zones.json` | map 坐标系中以米为单位的区域、工作单元、停靠点和途经点，每项都带元素 ID、分组或图层 |
| `spatial.json` | 清单：源文件及其 SHA-256、版本、坐标系、标定、栅格化规则、带图纸几何的区域、检查、文件和读回结果。模式：`schemas/spatial-1.0.schema.json` |

相同的图纸和规格文件写出相同的字节。每张地图都由一个与写出代码不共享任何代码的 PGM 和 YAML 读取器读回并比较：文件哈希、YAML 各字段、图像尺寸、按 map_server 自身三值规则统计的空闲、占用和未知栅格数、禁行栅格数，以及每个区域内部深处的一个探测栅格。探测栅格通过 YAML 的原点和分辨率定位，其状态必须与区域一致，其中心经逆变换回到图纸后必须位于该区域的图纸元素内。`docsvg spatial verify` 之后可以重新进行相同的比较；`locate` 给出栅格、其状态以及标记它的元素。

`revision` 把一切联系在一起：图纸的 SHA-256、规格文件的 SHA-256、标定版本，以及基于规则和所画区域计算的几何版本。`zones.json` 中也有同样的内容。

## 在 Nav2 中加载 {#nav2}

以下是这些文件的预期用法，docsvg 的测试中并未运行，请按你的 Nav2 版本确认。YAML 遵循 ROS 2 Humble 和 Jazzy 中 nav2_map_server 的格式。

```yaml
map_server:
  ros__parameters:
    yaml_filename: "maps/floor1/map.yaml"
filter_mask_server:
  ros__parameters:
    frame_id: "map"
    topic_name: "/keepout_filter_mask"
    yaml_filename: "maps/floor1/keepout_mask.yaml"
costmap_filter_info_server:
  ros__parameters:
    type: 0
    filter_info_topic: "/costmap_filter_info"
    mask_topic: "/keepout_filter_mask"
    base: 0.0
    multiplier: 1.0
global_costmap:
  global_costmap:
    ros__parameters:
      filters: ["keepout_filter"]
      keepout_filter:
        plugin: "nav2_costmap_2d::KeepoutFilter"
        enabled: true
        filter_info_topic: "/costmap_filter_info"
```

上面的 `type`、`base` 和 `multiplier` 见 `spatial.json` 的 `nav2.keepout.filter_info`。`zones.json` 中的停靠点和途经点是 `map` 坐标系中的位姿（x、y 为米，yaw 为弧度），可用于你自己的目标点或停靠配置。

这里没有验证的内容：在运行中的 map_server 或代价地图过滤器中加载这些文件，用任何仿真或真实机器人进行规划或行驶，以及机器人能否沿路线通过门和走廊。唯一的外形检查是静态的：给出 `robot.footprint_radius_m` 或 `robot.footprint` 后，每个停靠点和途经点会说明在该位姿下机器人外形覆盖的栅格是否全部空闲且在禁行区之外（`footprint_clear`）。

## 把路径画回图纸 {#overlay}

规划器的结果以 map 坐标系中的 JSON 返回：

```json
{
  "schema": "document-svg/spatial-path",
  "frame_id": "map",
  "calibration_revision": "floor1-2026-12",
  "status": "succeeded",
  "planner": "nav2 NavFn, my config",
  "poses": [[2.549, -0.951], [3.848, -0.201], [4.763, 3.214]]
}
```

`docsvg spatial overlay` 把它画进原始 SVG（使用 `--drawing`，必须是生成地图时的同一个文件），或画在根据清单绘制的区域之上，并报告路径经过的占用、未知和禁行栅格。以下情况不绘制任何内容：

| 代码 | 原因 |
|---|---|
| `planning-failed` | `status` 不是 `succeeded`：失败按失败报告，绝不当作空路径 |
| `empty-path` | 报告成功但位姿少于两个 |
| `status-missing` | 路径没有说明规划是否成功 |
| `frame-mismatch` | 坐标系不同或未给出 |
| `revision-missing`、`revision-mismatch` | 没有标定版本、版本不同，或 `geometry_revision` 不同：对这张图纸来说路径已过时 |
| `map-changed`、`drawing-changed` | 地图文件或图纸与清单记录的不同 |

位姿也可以写成 `{"x": …, "y": …}`，或与 `nav_msgs/Path` 相同的 `{"pose": {"position": {"x": …, "y": …}}}`，坐标系也可以用 `header.frame_id` 给出。

## 检查的内容 {#checks}

出现以下情况时，除 `spatial.json` 外不写出任何文件，并列出原因：

| 代码 | 含义 |
|---|---|
| `calibration-missing` | 没有标定 |
| `calibration-insufficient` | 控制点太少、重合或共线，或没有锚点 |
| `calibration-residual` | 某个控制点与拟合的距离超过 `max_residual_m`（默认 0.02 m） |
| `calibration-stale` | `source_sha256` 不是这张图纸的 |
| `calibration-mirrored` | 拟合使图纸成为镜像 |
| `scale-unknown` | 对没有单位的图纸（px、pt、无单位）或在没有 `drawing_scale` 时使用了 `declared` |
| `unit-mismatch` | `map_unit` 不是 `m`；图纸声明的单位与 `drawing_unit` 不同或没有声明；拟合与 `drawing_scale` 相差超过 1 % |
| `out-of-range`、`map-too-large` | 分辨率、阈值、厚度或外形超出范围；栅格超过 67,108,864 个 |
| `open-region`、`thickness-required`、`degenerate-region` | 未闭合的区域；没有 `thickness_m` 的开放墙或障碍物；没有面积的轮廓 |
| `unsupported-geometry` | 被规则选中但无法读取的元素（DXF 样条、块、SOLID 填充；SVG 图像） |
| `rule-invalid`、`spec-invalid`、`nothing-to-map` | 不选择任何元素或误用字段的规则；自相矛盾的规格；什么都没有选中 |
| `temporary-keepout` | 临时禁行区没有自己的 ID、没有面积，或 `expires` 无法读取 |

警告（`calibration-unverified`、未给出 `source_sha256` 时的 `calibration-unbound`、`control-point-outside-drawing`、`implausible-size`、`opening-not-convex`、`region-outside-map`、`pose-blocked`、`footprint-blocked`、`rule-overlap`、`rule-unmatched`）不会阻止生成地图。文字以及没有被任何规则选中的元素会列为未使用。

## 注意事项 {#pitfalls}

> [!WARNING]
> **地面的图片不是经过标定的地面。** px 和 pt 是屏幕和纸面单位。没有控制点，或没有声明的单位和图纸比例，就不会写出任何地图；与其相信打印的比例尺，不如在现场测量两三个点。

> [!WARNING]
> **含义只来自 ID 和图层。** 灰色填充不是墙，红色填充也不是禁行区，除非规则这样指定。每次运行后请检查 `unassigned` 和 `rule-unmatched`。

> [!WARNING]
> **停靠点下的栅格空闲，不代表能到达停靠点。** 外形检查是静态的，只在该位姿进行。机器人能否到达、经过哪些门，需要规划器和实际行驶来确认，docsvg 不做这些。

> [!WARNING]
> **没有在 ROS 中加载。** 文件遵循 map_server 的格式，并按其规则在这里读回，但没有启动 map_server、代价地图或规划器。在真实机器人之前，请先在仿真中试用。

## 相关页面 {#related}

- [根据机器人巡检提出地图更新](map-updates.md)：激光确认的差异，以及新地图的提案。
- [制作](fabrication.md): 使用相同的 SVG 和 DXF 读取，把实际尺寸的轮廓做成板件。
- [CAD、PCB 与 3D](cad.md): 把 DXF、DWG 等 CAD 文件显示为 SVG。
- [用于 AI 提示词的 SVG](ai.md#assistants): `docsvg mcp` 的工具，包括 `spatial_map`。
- [命令行](cli.md): 所有 `docsvg` 命令。
- [把机器人录制放到平面图上](robotlog.md): 读取带位置的机器人相机录制，并用此地图把发现放到图纸上。
