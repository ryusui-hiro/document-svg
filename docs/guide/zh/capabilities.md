# 功能一览

document-svg 读取一个文件，并把它的每一页绘制为一张 SVG 图像。

本页列出它接受什么输入、产生什么输出，以及你可以用它构建什么，让你在几分钟内判断它是否适合你的任务。

## 概览 {#glance}

| 你有 | 你得到 | 典型用途 |
|---|---|---|
| PDF、Word、Excel 或 PowerPoint 文件 | 每页、每张幻灯片或每个工作表一个 SVG，外加一份报告 | Web 应用中的预览、文档审阅、归档 |
| 图表（draw.io、BPMN、Graphviz、Mermaid、Visio） | SVG 格式的图表，文本保持为文本 | 文档、wiki、AI 提示词 |
| CAD、PCB、3D 或网格文件 | 图纸或线框视图 | 供没有 CAD 软件的人预览 |
| 数据文件（CSV、YAML、JSON、Jupyter、基因组学、GIS） | 易读的表格、树或地图 | 审阅和报告 |
| 图片（PNG、JPEG、TIFF、扫描件） | 保留明暗层次的矢量轮廓 | 标志、线稿、需要放大查看的扫描件 |
| SVG 页面 | PowerPoint、Word、Excel、PDF、draw.io、CAD、PNG 等 | 把结果交还给使用这些应用的人 |

一切都在你的机器或你自己的服务器上运行。不上传任何内容，也不需要账号。

## 可读取的格式 {#formats}

共 269 种格式，通过 577 个文件扩展名识别。它们分为七组：

| 分组 | 格式数 | 示例 |
|---|---|---|
| Office 与文档 | 55 | `.pdf`、`.docx`、`.xlsx`、`.pptx`、`.doc`、`.ppt`、`.odt`、`.rtf`、`.epub`、`.eml`、`.msg`、`.html`、`.md` |
| 图表 | 14 | `.drawio`、`.bpmn`、`.cmmn`、`.dot`、`.mmd`、`.puml`、`.d2`、`.excalidraw`、`.vsdx`、`.graphml` |
| CAD、CAM 与 3D | 40 | `.dxf`、`.dwg`、`.step`、`.iges`、`.ifc`、`.stl`、`.3mf`、`.gltf`、`.gbr`、`.kicad_pcb`、`.gcode` |
| 仿真与 CAE | 20 | `.vtk`、`.msh`、`.su2`、`.inp`、`.bdf`、`.k`、OpenFOAM 算例 |
| 数据与数学 | 131 | `.csv`、`.yaml`、`.toml`、`.ipynb`、`.sqlite`、`.geojson`、`.gpkg`、`.vcf`、`.fasta`、`.tex`、MathML |
| 栅格图像 | 8 | `.png`、`.jpg`、`.tif`、`.jp2`、`.dcm`（DICOM）、Netpbm |
| Windows 图元文件 | 1 | `.emf` |

有三篇指南深入介绍最常用的几组格式：[PDF 与 Office 文档](office.md)、[图表](diagrams.md)以及 [CAD、PCB 与 3D](cad.md)。

运行 `docsvg formats` 可列出全部格式，运行 `docsvg formats pdf --details` 可查看某一种格式的说明。[格式列表](https://ryusui-hiro.github.io/document-svg/formats.html)包含同样的信息，并且可以搜索。

每种格式都有一个评级，说明结果与原文件有多接近：

| 评级 | 含义 | 示例 |
|---|---|---|
| A，忠实 | 根据文件自身的几何图形和文本绘制 | PDF、OOXML、draw.io、DXF、STEP |
| B，描摹 | 把图片转换为矢量轮廓 | PNG、JPEG、Netpbm |
| C，重建 | 根据更简单的结构重建，因此布局是近似的 | `.doc`、`.ppt` |

## 输出什么 {#output}

每个输入都会得到一个文件夹：

```text
out/
├── page-0001.svg
├── page-0002.svg
└── conversion.json
```

- **自包含的 SVG。** 图像和渐变都在文件内部；文本使用常见的字体族名称。SVG 不含脚本、事件处理器或外部引用，因此可以放心显示。
- **文本保持为文本。** 你可以搜索和选中文本，屏幕阅读器也能读取它（PDF 文本也可以用 `--outline-embedded-pdf-text` 改为绘制成轮廓）。
- **如实的报告。** `conversion.json` 逐页列出哪些内容被近似处理或被跳过。参见[阅读转换报告](reports.md)。
- **稳定的输出。** 相同的输入、选项和版本会得到相同的字节，因此页面在 Git 中便于比较差异。
- **按需缩小文件。** `--svgz` 写出 gzip 压缩的页面，`--no-metadata` 去掉来源信息块。

## 写回其他格式 {#reverse}

`docsvg reverse` 把 SVG 页面打包为另一种文件。输出文件名决定格式：

| 输出 | 格式 |
|---|---|
| Office | `.pptx`、`.docx`、`.xlsx`（及其模板和启用宏的变体）、`.pdf` |
| 图表 | `.drawio`、`.dot`、`.mmd` |
| CAD 与 3D | `.dxf`、`.step`、`.iges`、`.stl`、`.obj`、`.ply`、`.3mf`、`.gcode`、Gerber、HP-GL、Excellon |
| 仿真 | `.msh`、`.vtk` |
| 数据 | `.csv`、`.md`、`.html`、`.tex`、图表 JSON |
| 图像与代码 | `.png`、`.jpg`、`.webp`、`.gif`、`.bmp`、React、Vue、Svelte、data URI |

Office 文件中的每一页都是一张矢量图片；原来的文本框、表格和公式不会被重建。用 `--embed-drawio-source` 转换的 draw.io 图表会恢复为可编辑的形状。`--editable` 会根据所画内容把 PowerPoint、Word、Excel 和 draw.io 输出重建为形状、文字、段落、单元格和连接线，并列出保留为图片的内容（[详情](cli.md#reverse-editable)）。

## 整理 SVG {#transform}

`docsvg transform` 适用于任何 SVG，而不仅是它自己的输出：

| 选项 | 效果 |
|---|---|
| `--minify` | 删除注释和空白 |
| `--precision N` | 把坐标舍入到 N 位小数 |
| `--remove-metadata` | 删除 `<metadata>`、`<desc>` 和 `data-*` |
| `--monochrome "#111827"` | 所有填充和描边使用同一种颜色 |
| `--responsive` | 去掉固定尺寸，让 CSS 可以缩放它 |
| `--clean-paths`、`--strip-empty-groups` | 删除无效的路径段和空组 |

输出文件名以 `.svgz` 结尾时会写出压缩文件，`.svgz` 输入也会被直接读取。

## 图片转矢量 {#tracing}

PNG、JPEG、TIFF 等图像会被描摹为带有多个灰度级的平滑轮廓（`--raster-tones`，1–16，默认 8）。扫描件或线稿在放大后仍保持清晰。参见[图像转 SVG](images.md)。

## 可以在哪里使用 {#where}

| 环境 | 方式 | 指南 |
|---|---|---|
| 终端和脚本 | `docsvg` 命令 | [命令行](cli.md) |
| Python 应用、notebook、API | `pip install document-svg` | [Python](python.md) |
| Node.js、Electron、构建工具 | `npm install document-svg` | [Node.js](node.md) |
| Rust 程序 | `cargo add document-svg` | [Rust](rust.md) |
| 网页，无需服务器 | WebAssembly 查看器 | [网页](web.md) |
| 拉取请求和 CI | GitHub Action | [CI](ci.md) |
| 生成式 AI 的提示词 | 把转换后的页面作为文本示例 | [AI 提示词](ai.md) |

## 它不做什么 {#limits}

- 它不运行文件中的任何内容：宏、脚本、表单动作和链接都保持惰性。
- 它不获取任何内容：外部图像、字体和包含文件会被跳过，并给出警告。
- 它不编辑文档，写回时也不重建 Office 结构。
- 布局遵循文件自身的几何图形，但并非每项功能都做到像素级一致。报告会说明哪里不同。
- 大小和页数上限会在超大或损坏的文件耗尽内存之前将其拦下：默认输入 512 MiB、每个解压后的部件 128 MiB、10,000 页。参见[安全与上限](https://ryusui-hiro.github.io/document-svg/safety.html)。

## 相关页面 {#related}

- [安装](installation.md): 根据你要调用它的环境安装对应的包。
- [快速入门](quickstart.md): 用五分钟转换第一个文件。
- [支持的格式](https://ryusui-hiro.github.io/document-svg/formats.html): 每种格式及其评级，可搜索。
- [document-svg 的工作原理](concepts.md): 一次转换会保留什么、近似处理什么。
