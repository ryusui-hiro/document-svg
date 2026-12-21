# 制作：从轮廓到零件

`docsvg fabricate` 把 SVG 或 DXF 图纸中的闭合轮廓做成指定厚度、带圆形通孔的板，使用真实单位，并把写出的每个文件读回来检查。

结果是制作文档 `fabrication.json`，它把轮廓的来源、单位和比例、轮廓本身、你给出的值、模型的提议以及实际执行的操作分开保存。修改一个值，就会根据这些操作重新生成零件，而不必再打开图纸。同时还会写出用于打印的网格（STL、OBJ）、用于切割的 2D 轮廓（DXF）和用于查看的图片（SVG）。

## 开始之前 {#before}

- 已安装 docsvg。参见[安装](installation.md)。
- 轮廓闭合的图纸：SVG 的路径和形状，或 DXF 的多段线、圆、圆弧以及首尾相接的直线。文字需要先转换为路径。
- 真实尺寸：图纸自己声明了尺寸（SVG 的 `width` 使用 `mm`、`cm` 或 `in`；DXF 的 `$INSUNITS`），或者由你给出比例或宽度。

## 制作一块板 {#quick}

```bash
# 以 mm 绘制的 120 x 60 mm 板，厚 3 mm，距左下角 20 mm 处开一个直径 6 mm 的孔
docsvg fabricate plate.svg --output out --thickness 3 --hole 20,20,6

# 以屏幕尺寸绘制的标志，做成宽 120 mm、厚 5 mm，写出 STL、OBJ 和 DXF
docsvg fabricate logo.svg --output logo --width 120 --thickness 5 --formats stl,obj,dxf,svg

# 同一零件改为厚 8 mm，根据操作重新生成，不读取图纸
docsvg fabricate --plan out/fabrication.json --set thickness=8 --output out-8mm
```

命令会输出零件的尺寸、每一项检查结果、每个文件的用途，以及它是否在公差内读回：

```text
Part: 120.0000 x 60.0000 x 3.0000 mm, 1 body, 2 hole(s), volume 21365.2365 mm^3
- Warning dxf-r12-units [profile.dxf]: DXF R12 tools may ignore or drop unit headers. Import as mm (fabrication.json frame.unit) and verify dimensions.
Wrote fabrication.json (operation-history, fabrication-json): not read back
Wrote part.stl (mesh, stl): read back within tolerance
Wrote profile.dxf (profile2d, dxf): read back within tolerance
Wrote preview.svg (visual-preview, svg): not read back
Status: ok
```

所有文件都在公差内读回时退出状态为 0；拒绝制作零件或读回不符时为 1，原因都写在 `fabrication.json` 里。`--json` 输出整个文档。

AI 智能体可以通过 `docsvg mcp` 的 `fabricate_profile` 工具，Rust 程序可以通过 `document_svg::fabrication::fabricate` 做同样的事：

```rust
use std::path::Path;
use document_svg::fabrication::{HoleSpec, PlanOptions, fabricate};

let options = PlanOptions {
    thickness: 3.0,
    holes: vec![HoleSpec { x: 20.0, y: 20.0, diameter: 6.0 }],
    ..PlanOptions::default()
};
let document = fabricate(Path::new("plate.svg"), Path::new("out"), &options, None)?;
```

## 发送到 3D 打印切片软件 {#3mf}

```bash
docsvg fabricate plate.svg --thickness 3 --formats 3mf --output print
```

在切片软件（PrusaSlicer、Bambu Studio、Cura 等支持 3MF 的软件）中打开 `print/part.3mf`。与 STL 不同，3MF 会在模型上写明单位（`fabrication.json` 的 `frame.unit`），切片软件无需猜测是毫米还是英寸。网格与 `part.stl` 是同一个闭合实体，使用零件单位，Z 轴向上，底面位于 z = 0。与其他网格一样，用 `docsvg` 的 3MF 读取器回读检查。

## 将零件导入 Blender {#glb}

```bash
docsvg fabricate plate.svg --thickness 3 --formats glb --output prop
docsvg fabricate --plan prop/fabrication.json --set thickness=6 --output prop-6mm
```

在 Blender 中选择“文件 → 导入 → glTF 2.0”，打开 `prop/part.glb`。将放置后的点 `(x, y, z)` 旋转为 `(x, z, -y)` 并换算成米，不镜像也不改变原点。回读时执行逆变换，按原公差检查单精度网格。默认仍导出 STL、DXF 和 SVG。

节点的 `extras` 记录源图纸的 SHA-256 和对 `fabrication.json` 中轮廓及操作的引用，不含本地路径或图纸原文。修改参数不会改变单个零件的 `partId`，但图纸字节改变时会更新。GLB 本身不是参数化 CAD，请保留操作记录以便重新生成。

| `extras` 键 | 值 |
|---|---|
| `partId` | `sha256:<源图纸 SHA-256>#part` |
| `sourceSha256` | 生成操作记录所用图纸的 SHA-256 |
| `recipe` | `fabrication.json` |
| `contours`、`operations`、`creationOperation` | 指向操作记录的 JSON Pointer：轮廓、全部操作、生成实体的拉伸 |
| `frameUnit`、`origin` | 操作记录的单位和原点 |
| `placedAxes`、`metresPerUnit` | glTF 各轴的来源（`["x", "z", "-y"]`）和比例：glTF = (x, z, −y) × `metresPerUnit` |

要回到操作记录的坐标系，取 (x, −z, y) 再除以 `metresPerUnit`。这是旋转而非镜像，因此面的顶点顺序不变，法向仍朝外。文件只含一个由位置和索引组成的网格，没有外部 URI、扩展、材质、纹理、法线或动画。docsvg 的测试按测试能检查的 glTF 2.0 规则（文件头、块长度与填充、缓冲区和视图长度、访问器 min/max、索引范围）检查文件，并独立回读；CI 还会把测试用的板以 mm、英寸和改变厚度后重新生成三种方式导出，用 Khronos glTF Validator 检查，要求没有错误和警告（`scripts/validate-glb.cjs`）。同一作业随后用 Blender 自带的 glTF 导入器（Blender 5.3.1，`bpy` 模块）打开每个文件，并检查 Blender 生成的零件（`scripts/check-glb-blender.py`）：只有一个名为 `part` 的对象，节点的 `extras` 成为自定义属性；尺寸；所有角点都在且没有镜像的角点；孔的中心和半径；网格封闭且面朝向材料外侧；体积。用 Blender 的 Python 运行该脚本，也能以同样方式检查你自己的文件。

## 尺寸、单位与坐标轴 {#units}

SVG 的 `px`、`pt` 和无单位长度是屏幕或页面单位，不是物理尺寸，因此 docsvg 不把它们当作尺寸。尺寸的来源记录在 `frame.scale_status` 中：

| `scale_status` | 条件 | 需要做什么 |
|---|---|---|
| `declared` | SVG 根元素的 `width`/`height` 使用 `mm`、`cm` 或 `in`，或 DXF 声明了 `$INSUNITS` | 无 |
| `specified` | `--scale`（每个图纸单位对应的零件单位数） | 无 |
| `fit-width` | `--width`：轮廓按相同比例缩放到该宽度 | 无 |
| `estimated` | `--assume-css-units`：按每英寸 96 px 换算；会警告这是估计值 | 切割前确认尺寸 |
| `required` | 以上都不是 | 给出 `--scale` 或 `--width`：否则不制作任何东西 |

`--unit` 选择零件的单位（`mm`、`cm`、`m`、`in`；默认 `mm`）。零件的 x 即图纸的 x；y 朝上，因此 y 朝下的 SVG 会在 y 方向镜像；z 是挤出方向，从 0 到厚度。`--origin` 把 (0, 0) 放在轮廓的左下角（默认 `bbox-min`）、中心（`bbox-center`）或图纸自身的原点（`source`）。孔的位置使用这个坐标系。SVG 中的所有变换（缩放、旋转、嵌套的组、根元素的 `viewBox`）都在测量前应用。

`--tolerance`（默认 0.01 mm）是曲线折线化的误差上限，也是测量值与指定值之间允许的差值。圆形轮廓（SVG 的圆、DXF 的圆）会被识别出来，并按该公差切成真正的圆。

## 检查的内容 {#checks}

轮廓按包含关系嵌套：轮廓内的轮廓是孔，孔内的轮廓是岛。出现以下情况时不制作任何东西，`fabrication.json` 会列出原因以及它来自哪个元素或实体：

| 代码 | 含义 |
|---|---|
| `open-contour` | 轮廓不闭合（两端距离超过公差） |
| `self-intersection` | 轮廓与自身相交或相接 |
| `contours-cross` | 两个轮廓，或孔与轮廓，相交或相接 |
| `hole-outside-material`、`hole-overlaps` | 孔不在材料上，或完全包住了另一个轮廓 |
| `too-thin`、`feature-too-small` | 壁、缝隙或孔比 `--min-feature` 窄（默认 0.5 mm；0 表示不检查） |
| `scale-required` | 尺寸未知 |
| `unsupported-geometry` | docsvg 无法使用的 SVG 文字或图像、DXF 样条曲线、块或实体；`--skip-unusable` 会排除并列出它们 |

公差内的缺口会被闭合，重复的顶点会被合并，画了两次的轮廓只使用一次；这些都报告为 `repaired`。DXF 中的文字、尺寸标注和填充图案是注释，列为已忽略。

## 操作与重新生成 {#operations}

操作只有固定的几种，以 JSON 形式保存在 `operations` 中：

| `op` | 作用 |
|---|---|
| `profile` | 按 id 选取轮廓作为截面 |
| `extrude` | 沿 +z 方向把截面挤出 `distance` |
| `hole` | 在 `center` 开一个直径为 `diameter` 的圆形通孔 |
| `placement` | 把完成的零件绕 +z 轴旋转 `rotate_deg`，再平移 `translate` |

数值可以是值本身，也可以是指向 `parameters` 中某个名称的 `{"param": "thickness"}`。`--set NAME=VALUE`（MCP 工具中为 `set`）修改参数后，会根据保存的轮廓和操作重新生成零件，不读取图纸。轮廓保持提取时的样子，`source.sha256` 说明它来自哪个文件。

## 文件及其用途 {#outputs}

| 文件 | `capability` | 内容 |
|---|---|---|
| `fabrication.json` | `operation-history` | 操作和参数：可编辑并再次运行。模式为 `schemas/fabrication-1.0.schema.json` |
| `part.stl`、`part.ascii.stl`、`part.obj` | `mesh` | 以零件单位、已放置好的闭合三角网格。可以打印，但不含操作和参数 |
| `part.glb` | `mesh` | 以米为单位、Y 轴向上的闭合网格。按 glTF 2.0 导入。 |
| `part.3mf` | `mesh` | 同一闭合网格的 3MF 包，声明了零件单位，供 3D 打印切片软件使用 |
| `profile.dxf` | `profile2d` | 放置前的 2D 切割轮廓（DXF R12，设置了 `$INSUNITS`，孔在 `CUT_INNER` 图层，圆孔写为圆） |
| `preview.svg` | `visual-preview` | 用于查看的俯视图，不是制造文件 |

**请核对 DXF 的导入单位。** 将 `fabrication.json` 与原始轮廓一起保存，按 `frame.unit` 而非源图的单位导入。回读只检查刚写出的文件。有些 R12 工具会忽略 `$INSUNITS`，或在重新保存时丢弃 `$INSUNITS` 和 `$MEASUREMENT`，即使坐标不变。例如，宽 120 mm 的板用 `--unit in` 导出后，宽度数值约为 4.724409。按英寸导入，确认换算后为 120 mm，而不是 4.724409 mm。

每个网格和 DXF 都会由一个与写出代码不共享任何代码的读取器从磁盘读回并测量：宽度、深度、厚度、体积、每条边是否连接两个方向一致的三角形，以及厚度一半处的截面，由它得到实体和孔的数量、每个孔的中心和直径。比较结果保存在 `result.outputs[].readback` 中；差值超过公差时状态为 `readback-failed`。不会写出 STEP 或其他 B-rep 实体（`capabilities.brep` 为 false）。

## 来自模型的提议 {#proposals}

模型可以提议参数和操作，例如“改为厚 5 mm，并在左下角加一个 4 mm 的孔”：

```json
{
  "origin": "model name and version",
  "prompt": "Make it 5 mm thick and add a 4 mm hole at the lower left",
  "parameters": {"thickness": 5, "mount.x": 10, "mount.y": 10, "mount.diameter": 4},
  "operations": [
    {"op": "profile", "id": "profile", "contours": ["c1", "c2"]},
    {"op": "extrude", "id": "extrude", "profile": "profile", "distance": {"param": "thickness"}},
    {"op": "hole", "id": "mount", "target": "extrude", "center": [{"param": "mount.x"}, {"param": "mount.y"}], "diameter": {"param": "mount.diameter"}}
  ]
}
```

`--proposal FILE` 把它与计划分开记录在 `proposal` 中；`--accept-proposal` 使用它的参数和操作。提议只是数据。上述操作之外的任何内容，例如 CadQuery 或 OpenSCAD 脚本，都会附带原因被拒绝，docsvg 从不运行它们。要使用这类代码，请把它转换为这些操作，或在 docsvg 之外的隔离执行器中运行，只带回结果。身份认证、模型调用和机器控制也不属于 docsvg。

## 评估模型（在 CI 之外） {#live-evaluation}

测试只使用固定的合成图纸和固定的操作，CI 中不运行模型。要衡量一个模型，请自行运行：

1. 选择尺寸已知的图纸，为每个请求写下目标值（例如“宽 120 mm、厚 5 mm、距各角 10 mm 处开 6 mm 的孔”）。
2. 让模型按上面的格式给出提议，原样保存。
3. 运行 `docsvg fabricate DRAWING --proposal PROPOSAL --accept-proposal --output runs/MODEL/CASE`。
4. 修改一个参数再运行一次（`--plan runs/MODEL/CASE --set thickness=8`），看结果是否仍可编辑。

为每个案例记录：模型及其版本、请求、提议是否得以应用（生成成功率）、相对于你所请求的值（而不是模型自称的值）的读回比较、修改参数后能否重新生成，以及失败时的拒绝代码。预览看起来像不算成功，只有测量得到的比较才算数。

## 注意事项 {#pitfalls}

> [!WARNING]
> **没有声明尺寸的图纸不会被测量。** px 和 pt 是屏幕和页面单位。请给出 `--scale` 或 `--width`，或用 `--assume-css-units` 接受估计值并加以确认。参见[尺寸、单位与坐标轴](#units)。

> [!WARNING]
> **使用的是轮廓，不是填充或描边。** 几何形状是路径的中心线；不使用描边宽度和填充颜色，文字必须转换为路径。相接的轮廓会被拒绝，而不是合并。

> [!WARNING]
> **只有一块板上的通孔。** 一个截面、一次挤出、圆形通孔和一次放置：暂不支持盲孔、倒角、多种高度或 B-rep 输出。

> [!WARNING]
> **预览只是图片。** 请用 `profile.dxf` 切割、用网格打印；`preview.svg` 只用于查看。

## 相关页面 {#related}

- [CAD、PCB 与 3D](cad.md): 以 SVG 查看 CAD 和 3D 文件，以及用 `reverse` 挤出 SVG。
- [用于 AI 提示词的 SVG](ai.md#assistants): `docsvg mcp` 的工具，包括 `fabricate_profile`。
- [命令行](cli.md): 所有 `docsvg` 命令。
- [Rust](rust.md): 从 Rust 调用 document-svg。
