# CAD、PCB 与 3D

docsvg 把 CAD 图纸、3D 模型、电路板和加工文件绘制为 SVG，因此任何人无需创建它们的软件即可查看。

图纸和模型通常需要那些软件才能查看；有了 SVG 视图，审阅者、客户或网页就能看到零件、平面图或电路板。本指南介绍每种文件会变成什么，以及哪些内容会被省略。

![示例 DXF 平面图，已转换为 SVG，每个图层保留各自的颜色](https://ryusui-hiro.github.io/document-svg/assets/samples/dxf/page-0001.svg)

## 开始之前 {#before}

- 已安装 docsvg 或其中一个包。参见[安装](installation.md)。
- 运行示例需要仓库的检出目录，其中包含 `samples/source/` 中的文件。

## 每种文件会变成什么 {#mapping}

| 输入 | 扩展名 | 视图 | 从 SVG 转回 |
|---|---|---|---|
| 2D 图纸 | `.dxf`（ASCII 和二进制）、`.dwg` | 按坐标绘制的图纸，每个图层一个组 | `.dxf`（AutoCAD R12） |
| 实体和曲面模型 | `.step`、`.stp`、`.iges`、`.igs` | 边和曲线的等轴测线框图 | `.step`、`.iges` |
| 建筑（BIM） | `.ifc`、`.ifcxml`、`.ifczip` | 建筑构件的着色等轴测视图 | 否 |
| 网格和 3D 打印 | `.stl`、`.obj`、`.ply`、`.3mf`、`.off`、`.gltf` | 着色等轴测视图 | `.stl`、`.obj`、`.ply`、`.3mf`（拉伸） |
| 印制电路板 | `.gbr` 及 Gerber 各层扩展名、`.drl`、`.kicad_pcb` | 从上方看的铜箔、焊盘、钻孔和外形 | Gerber、Excellon |
| 加工 | `.gcode`、`.nc`、`.plt`（HP-GL） | 刀具路径和笔的移动 | G-code、HP-GL |
| 仿真网格 | `.vtk`、`.msh`、`.su2`、`.inp`、`.bdf` 等 | 网格轮廓；部分格式会按文件中的某个值着色 | `.vtk`、`.msh` |
| 点云 | `.e57`、`.las`、`.pcd`、`.pts`、`.xyz` | 等轴测视图中的点 | 否 |

可以用示例文件试一试：

```bash
docsvg samples/source/sample.dxf --output out/plan
docsvg samples/source/sample.step --output out/part
docsvg samples/source/sample.ifc --output out/building
docsvg samples/source/sample.gbr --output out/board
```

## DXF 和 DWG {#dxf}

DXF 图纸在[下文比较](#autocad)的范围内按 AutoCAD 的打印效果绘制：直线、曲线、填充、文字、块、尺寸、引线和表格，使用各自的颜色、线型和线宽。冻结、隐藏以及设为不打印的图层会被省略。

每个图层都会成为一个独立的 SVG 组，因此网页可以用 CSS 显示或隐藏图层：

```html
<style>
  .plan #layer-FURNITURE { display: none; }
</style>
<div class="plan"><!-- inline the converted SVG here --></div>
```

组的 `id` 是 `layer-` 加上图层名，`data-semantic-role` 则是 `cad:layer:` 加上图层名。

只有 Release 11/12（`AC1009`）格式的 DWG 会读取真实的几何图形：直线、圆弧、圆、多段线、实体、文本、块和尺寸标注。其他版本的 DWG 只会得到文件头信息的预览，而不是图纸本身。要查看完整内容，请在 CAD 工具中另存为 DXF。

### 与 AutoCAD 的接近程度 {#autocad}

线宽、虚线、文字和填充的规则，是在 AutoCAD 2020、2021 和 2026 打印为 PDF 的 14 张图纸上测量得出的。这些 PDF 中的线条和文字，平均有 1.6% 在转换后的页面上缺失或位置不符；调整之前是 16.6%，而且没有警告。

| 项目 | 在转换后的页面上 |
|---|---|
| 线型 | 按 `LTSCALE` 和对象自身的比例绘制文件中的图案，并像 AutoCAD 那样配合线的长度：两端都是短划，短于一个图案的线画成实线。线中的文字和 AutoCAD 自带的形也会绘制 |
| 线宽 | 以纸面毫米为准，不随图纸大小变化。有宽度或渐变宽度的多段线按其宽度绘制 |
| 文字 | 大写字母的高度等于文字高度，行距为高度的 5/3，在文本框处换行，并绘制堆叠公差、边框和背景 |
| 填充 | 绘制文件定义的图案线条，孤岛留空；也绘制实体填充和渐变 |
| 表格、尺寸、引线 | 表格和尺寸使用 AutoCAD 保存的图形；多重引线带有箭头、文字、块和边框 |
| 块 | 反映 ByBlock 和 ByLayer 的颜色、线型、图层，以及属性和阵列 |
| 布局 | 第一页是模型空间。有自身内容的布局连同其视口成为后面的页面 |

仍有一些地方看起来不同。除表中注明“无警告”的以外，图纸中含有时会写入 `conversion.json`：

| 不同之处 | 原因与对策 |
|---|---|
| AutoCAD 形字体（`txt.shx`、`romans.shx`、`gbcbig.shx` 等）的字形 | 字体文件不在图纸中，也不会读取。用高度和宽度相同的无衬线字体代替，位置不变，但字形不同 |
| 查看者电脑上没有的 TrueType 字体 | 浏览器会选用别的字体，并拉伸到应有的宽度。只有查看者的电脑才知道，因此无警告。对策见 [Office 文件中的字体](office.md#fonts) |
| 打印样式（`monochrome.ctb` 等） | 它们是单独的文件，不会读取。颜色和线宽以图纸为准，因此以黑色打印的图纸也会显示图层颜色 |
| 文件未注明纸张时的线宽 | 按打印在 A3 上处理，与其他幅面相比会显得较细或较粗（无警告） |
| 三维实体、曲面、网格（`MESH`）、PDF 参考底图、OLE 对象 | 不绘制；警告会列出类型和数量 |
| 图像和外部参照 | 从不打开；图像显示为空框 |
| 渐变 | 用最接近的双色 SVG 渐变绘制 |
| 上下遮挡顺序 | 对象按图层分组，因此图层交叉处，一个图层会整体位于另一个之上（无警告） |
| 布局中不是从正上方观看的视图 | 不绘制 |

如果图纸必须与打印结果完全一致，请先打印为 PDF，再转换该 PDF。

## STEP 和 IGES {#step}

模型绘制为等轴测线框图：每个面的边，包括圆、椭圆、裁剪曲线、组合曲线和 NURBS。这能清楚地显示零件的形状。它不是着色或消隐渲染，也不显示颜色和材质。

## SXF (P21) 图纸 {#sxf}

`FILE_SCHEMA` 为 `ASSOCIATIVE_DRAUGHTING`（AP202，日本公共工程电子交付所用 SXF 的 P21 格式）的 Part 21 文件是图纸而不是模型。无论扩展名是 `.p21`、`.stp` 还是 `.step`，都按图纸幅面绘制，而不是线框。每个视图保留原点、旋转和比例，每个图层成为一个组，用 `\X2\...\X0\` 等 Part 21 转义写成的标签输出为日文文本。子图（部分図）在图纸上每个放置处按各自的位置、旋转和比例绘制；无法放置的子图连同其 ID 记录在 `conversion.json` 中，页面标记为部分预览。

读取范围只用自制的测试图纸核对过，未与 SXF 规范或公开示例图纸比对。只有能确定文字属于哪个尺寸或引出线时才绘制：文字按原样绘制，并绘制尺寸线、引出线和箭头（按固定比例），`conversion.json` 报告从文字读出的数值、单位和公差，以及数值是否与所绘尺寸线长度一致。`docs/SXF_FIDELITY.md` 列出哪些是精确、近似或未绘制。其他尺寸、符号、填充、椭圆、样条等范围外的内容不绘制：`conversion.json` 按类型、数量和图纸列出，页面标记为部分预览。无法读取图纸尺寸、纸面单位或可绘制内容的文件会被拒绝，不写出任何文件。若只想查看图纸和实体数量而不绘制，运行 `docsvg inspect-p21 drawing.p21`。这不是 SXF 合规或电子交付规则的检查。

也读取 SXF 的另一种格式 SFC 文件：`.sfc` 文件，或数据段中带有 `/*SXF ... SXF*/` 特征注释的任何 Part 21 图纸，都按与 P21 相同的路径绘制，因此同一图纸无论哪种格式，图纸、图层、线、圆弧、文字和子图都相同。不绘制的特征（椭圆、尺寸、引出线、填充、样条、图像、未知特征）列在 `conversion.json` 的 `sfc` 下，页面标记为部分预览。头部未写明 SXF Ver.2 或 Ver.3、特征注释损坏或没有图纸的文件会被拒绝。文字串（`\'...\'`，Shift_JIS）、头部的文件版本和块的顺序遵循日本国土交通省 SXF Ver.3.1 规范的 SFC 附录，并在 4 个公开示例上与对应的 P21 文件做了比较（4 个均为部分预览）。`SCADEC_API_Ver3.10$$3.0` 这样的头部表示文件版本 3.0；`$$` 之前的库版本作为 `sfc.api_version` 单独报告，不会当作文件版本使用。这不是 SXF 符合性检查。

## IFC {#ifc}

IFC 建筑模型绘制为其构件的着色等轴测视图：带有三角化或拉伸几何的墙、楼板和其他构件，放在模型指定的位置。报告会说明哪些内容没有显示：

```text
IFC materials, object properties, units, georeferencing, and project hierarchy are not displayed; mesh geometry is shaded with a neutral preview style
```

## 网格 {#meshes}

OBJ、PLY、3MF 和其他网格以带简单着色的等轴测视图绘制，因此零件的形态一目了然。只有点的 PLY 文件会保留其颜色。STL 绘制为高度中间处的截面：孔保持镂空，标签给出零件尺寸，该高度上不闭合的轮廓（网格在此处有缺口）以虚线绘制并作为警告报告。整个网格也会检查：闭合网格在标签中给出体积，不闭合或内外翻转的网格因可能无法作为实体打印而给出警告。

`reverse` 可以反向转换：把一页 SVG 的闭合轮廓拉伸成可打印的闭合板（STL、OBJ、PLY 或 3MF），便于把标志或标牌变成零件。它的做法与 `docsvg fabricate` 相同：页面以毫米计量（按 SVG 声明的尺寸，否则按每英寸 96 px），y 与页面一样朝上，孔保持镂空，凹形轮廓不变形。`--thickness` 以毫米设定板的厚度（默认 3）；3MF 声明毫米，切片软件按正确尺寸读取。文字、图像和不闭合的线不会放入，并在警告中计数：

```bash
docsvg reverse logo.svg --output logo.stl --thickness 2
```

需要核对尺寸、贯通孔和记录步骤的零件，请使用 [`docsvg fabricate`](fabrication.md)。

## 电路板和加工 {#pcb}

Gerber（RS-274X）图层按其光圈和闪光绘制，Excellon 文件绘制为钻孔，KiCad 电路板绘制为走线、焊盘、外形和填充区域。G-code 显示刀具路径，HP-GL 显示笔的移动。对于 3D 打印机的 G-code，只有挤出耗材的移动画为实线，空移画为虚线，并在标签中给出层数、耗材长度、打印尺寸以及喷嘴和热床温度。切片软件标明了每段移动打印的内容时（Cura、PrusaSlicer、OrcaSlicer、Bambu Studio 等的 `;TYPE:`），挤出部分会像切片预览一样按外墙、内墙、顶底面、填充、支撑、裙边和边缘分色并附图例，切片软件估算的时间和耗材类型也会加入标签。两层以上的打印在总览之后每层一页（超过 12 层时取第一层、最后一层和其间均匀分布的层，共 12 页），并以灰色叠加下面一层。这样就能在电路板或加工任务交给制造商或机床之前快速目视检查。

## 单位与比例 {#units}

图纸会缩放到适合页面的大小（SXF 图纸保持其幅面，见 [SXF (P21) 图纸](#sxf)）。文件中声明的单位不用于确定比例，因此要按 1:1 打印，需要根据原文件计算比例。目标是一个用于查看的视图，而不是可测量的图纸。要根据图纸的轮廓按真实尺寸制作零件，请使用 [`docsvg fabricate`](fabrication.md)。

## 从不做的事 {#safety}

CAD 文件可能引用其他文件，也可能带有脚本。docsvg 只读取传给它的那个文件：外部参照、链接的模型、图像、库和宏都不会被打开或运行。大小上限适用于每个文件，以及 `.ifczip` 或 `.3mf` 等归档中的每个部分。

## 注意事项 {#pitfalls}

> [!WARNING]
> **是视图，不是可测量的图纸。** 图纸会缩放到适合页面的大小，文件中声明的单位不用于确定比例。参见[单位与比例](#units)。

> [!WARNING]
> **大多数 DWG 文件只显示文件头信息。** 只有 Release 11/12（`AC1009`）格式的 DWG 会读取真实的几何图形。要查看完整内容，请另存为 DXF。

> [!WARNING]
> **STEP 和 IGES 是线框图。** 会绘制边和曲线；不绘制着色、消隐线、颜色和材质。

> [!WARNING]
> **不会打开被引用的文件。** 外部参照、链接的模型、图像、库和宏都会被跳过。参见[从不做的事](#safety)。

## 相关页面 {#related}

- [支持的格式](https://ryusui-hiro.github.io/document-svg/formats.html): 每种 CAD、CAM、3D 和仿真格式及其评级。
- [命令行](cli.md#reverse): 把 SVG 写回 DXF、STEP、STL 或 G-code。
- [制作](fabrication.md): 根据轮廓按真实尺寸制作带孔的板，并检查和读回。
- [document-svg 的工作原理](concepts.md): 为什么每种格式都会变成同一类 SVG。
- [安全与上限](https://ryusui-hiro.github.io/document-svg/safety.html): 适用于每个文件的大小上限。
