# 命令行

`docsvg` 命令每次运行把一个文件转换为每页一个 SVG 和一份报告。

本指南介绍日常命令、最常用的选项、转换大量文件、把 SVG 写回 Office 及其他格式，以及整理 SVG。所有选项都列在[参考](https://ryusui-hiro.github.io/document-svg/reference.html#cli)中。

## 开始之前 {#before}

- 已安装 `docsvg`，并且它在你的 `PATH` 中：`docsvg --version` 会打印其版本。参见[安装](installation.md#cli)。
- 每次转换都用一个新的或空的文件夹存放输出。

## 转换文件 {#convert}

```bash
docsvg report.pdf --output preview/report
```

- 格式由文件扩展名决定。当扩展名缺失或过于通用（`.xml`、`.json`、`.txt`）时，docsvg 还会查看文件的开头字节。
- `--output` 必须是新的或空的文件夹。docsvg 从不覆盖或删除文件：如果该文件夹中已有任何内容，命令会在写入之前停止。
- 成功时命令以状态 0 退出。失败时以 1 退出，并把问题输出到标准错误。`Caused by:` 行以错误类型开头：`invalid input`、`unsupported input`、`safety limit exceeded` 或 `I/O error`。

```text
Error: failed to convert report.pdf into preview/report

Caused by:
    invalid input: output directory must be empty
```

在尝试之前检查某种格式是否受支持：

```bash
docsvg formats dxf --details
docsvg formats "visio" --lang ja
```

## 最常用的选项 {#options}

| 选项 | 适用场景 |
|---|---|
| `--jobs 4` | PDF 页数很多。同时转换这么多页；其他格式逐页转换。 |
| `--max-pages 20` | 拒绝转换超过 20 页的 PDF，并非只转换前 20 页。要选择提供给 AI 的页面，请用 `docsvg prompt report.pdf --pages 1-3`。 |
| `--precision 2` | 希望文件更小。页面上的位置保留 2 位小数，而不是 5 位。在放大绘制的组内会多保留位数，在缩小绘制的组内会少保留，因此绘制位置同样精确。 |
| `--no-metadata` | 不希望在每个 SVG 中保存源文件名和转换器版本。 |
| `--svgz` | 需要 gzip 压缩的 `page-NNNN.svgz` 文件，大小约为三分之一。 |
| `--json` | 由脚本读取结果。完整报告既输出到标准输出，也写入 `conversion.json`。 |
| `--stencils shapes.xml` | draw.io 图表使用了自定义形状库。没有该库时，这类形状会绘制为带标签的方框。 |
| `--embed-drawio-source` | 希望之后在 draw.io 中把该 SVG 作为可编辑图表再次打开。 |
| `--outline-embedded-pdf-text` | PDF 或 Word 文件的嵌入字体必须显示得完全准确，且文字不需要可选中。请确认字体许可允许这样做。 |
| `--password PASSWORD` | PDF 需要密码才能打开。命令运行期间，同一台机器上的其他用户可以看到命令行。 |

安全上限（`--max-input-mib`、`--max-entry-mib`、`--max-xml-events`）用于阻止过大或恶意的文件。处理不受信任的上传文件时请调低它们；不要只为了让某个难处理的文件通过而调高它们。

## 在脚本中读取结果 {#json}

```bash
docsvg slides.pptx --output out/slides --json > report.json
jq '.page_count, [.pages[] | select(.warning_count > 0) | .number]' report.json
```

这会输出页数以及有警告的页面编号。输出文件夹中的 `conversion.json` 内容相同。

## 转换大量文件 {#batch}

docsvg 每次运行只接受一个输入，因此用循环来转换一个文件夹。每个文件都有一个以其名称命名的输出文件夹：

```bash
for f in documents/*.{pdf,docx,xlsx,pptx}; do
  [ -e "$f" ] || continue
  docsvg "$f" --output "preview/$(basename "${f%.*}")" || echo "failed: $f" >&2
done
```

在 PowerShell 中：

```powershell
Get-ChildItem documents -Include *.pdf,*.docx,*.xlsx,*.pptx -Recurse | ForEach-Object {
  docsvg $_.FullName --output "preview/$($_.BaseName)"
}
```

要利用所有核心，可以同时运行多个转换。使用 GNU parallel 或 xargs：

```bash
ls documents/*.pdf | xargs -P 4 -I{} sh -c 'docsvg "$1" --output "preview/$(basename "$1" .pdf)"' _ {}
```

一个文件失败不会让其他文件停止。检查退出状态或 `failed:` 行，找出需要查看的文件。

## 把 SVG 写回其他格式 {#reverse}

`docsvg reverse` 把 SVG 页面打包为另一种文件。输出扩展名决定格式：

```bash
docsvg reverse out/slides --output slides-copy.pptx    # one slide per SVG page
docsvg reverse out/report --output report.pdf
docsvg reverse diagram.svg --output diagram.drawio
docsvg reverse plan.svg --output plan.dxf
docsvg reverse page-0001.svg --output page.png
```

- 对于 PowerPoint、Word、Excel、PDF、draw.io 和 HTML，一个包含页面的文件夹会变成一个多页文件。PNG、WebP、DXF、STL、代码以及大多数其他格式只接受一个 SVG。
- 在 Office 输出中，默认每个页面是一张矢量图片。原来的幻灯片版式、段落和单元格公式不会重建。你可以在图片上绘制、调整其大小，并在其周围添加文字。
- 用 `--embed-drawio-source` 生成的 SVG，经 `reverse … .drawio` 后会恢复为可编辑的形状；其他 SVG 会变成图表中的一张图片，除非加上 `--editable`。

### 用可编辑的形状和文字代替图片 {#reverse-editable}

加上 `--editable` 后，PowerPoint、Word、Excel 和 draw.io 输出会根据 SVG 所画的内容重建：

```bash
docsvg reverse out/slides --output slides-editable.pptx --editable
docsvg reverse out/flow --output flow.drawio --editable --json
```

| 输出 | 变为可编辑的内容 | 保留为图片的内容 |
|---|---|---|
| `.pptx` | 矩形、椭圆、线条和轮廓成为形状（含填充、渐变和虚线；线端标记按形状和最接近的大小成为线端：箭头、开口箭头、圆点和菱形），文字成为文本框，嵌入的 PNG、JPEG、GIF 成为图片，组成为组。像 docsvg 绘制 Word 表格那样无缝拼成网格的矩形及其中的文字，成为一个带合并单元格的原生表格。Figma、Inkscape 或 `feDropShadow` 写出的投影滤镜成为形状的阴影；Figma 写出的图片填充成为裁成矩形、圆角矩形或椭圆的图片（含裁剪和轮廓） | 使用其他滤镜（模糊、发光、内阴影）、蒙版、混合模式、平铺图案、非矩形裁剪、嵌套 `<svg>` 或路径文字的元素，各自成为一张小图片 |
| `.docx` | 水平的文字按阅读顺序成为段落（含字体、字号、颜色和行距）；嵌入图片和图片填充固定在原来绘制的位置，带裁剪、轮廓和阴影；位于其他文字旁、无法随正文排列的文字成为页面上原位置的文本框 | 线条、填充和其他矢量图形，作为每页文字后面的一张图片；旋转的文字也留在这张图片中 |
| `.xlsx` | docsvg 从 `.xlsx` 绘制的工作表的单元格：值（数字带数字格式）、字体、填充、边框、合并单元格、列宽和行高，按工作表合并为一张工作表。页面设置也根据单元格在页面上的位置读回：纸张大小、方向、页边距、缩放、水平居中，以及作为打印标题重复的行，因此按相同的分页打印。其他页面成为列和行按图形确定的工作表：文字放入单元格（跨多个单元格的行会合并），只有填充的矩形成为单元格填充，水平和垂直的直线成为边框，其他形状、线条、图片，以及与之重叠、旋转或混合多种样式的文字，成为固定在单元格上的形状、图片和文本框。纸张为页面大小，缩放到一页，并以整页为打印区域。超过 Excel 上限（每行 409 pt、每列 1785 px）的间隔会分成多行或多列，页面大小保持不变；这类工作表隐藏 Excel 的网格线。形状保留其渐变 | 其他页面中不支持的元素各自成为单元格上方的图片；工作表上的图形成为覆盖在单元格上的图片 |
| `.drawio` | 矩形、圆角矩形和椭圆成为 draw.io 形状，其他轮廓成为用内联模具绘制的形状，居中的文字成为其下方形状的标签，线条和曲线成为连接到所接触形状的连接线（曲线的路径点经过拟合，使 draw.io 自己的曲线连接线与其相差不超过 1 像素），图形中的组成为 draw.io 组，投影以及 draw.io 在形状下方画的平面阴影副本成为 draw.io 阴影，圆角路径以拐角为路径点并保持圆角，线端标记成为形状和大小相符的 draw.io 线端（实心箭头、开口箭头、圆点和菱形），图片填充成为裁成其形状的图像单元格 | 图像和不支持的元素成为图像单元格。带有图表源数据的页面与不加 `--editable` 时一样从源数据恢复 |

这是对所画内容的读取，而不是对原文件的读取。位置、字体和换行是近似的，原应用的样式、版式、表格、图表和公式不会恢复；PowerPoint 原生表格也是根据画成网格的单元格重建的，不带原表格的样式。警告和 `--json` 报告中的 `editable` 会统计重建的数量，并列出每个保留为图片的元素及其原因；输出为 PowerPoint 时会统计原生表格的数量（`tables`，其单元格计入 `cells`）；输出为 Word 时，还会统计矢量图形作为文字后面一张图片的页数（`background_pictures`），没有任何内容保留为图片时也会明确说明。只用于放置整个页面的组（如 draw.io 的页面或工作表的打印区域）不会保留为组，以免单击一次就选中整个页面。阴影保留颜色、不透明度和偏移，但各应用的模糊方式不同，柔和程度是近似的。页眉、页脚、打印区域等不会在页面上留下痕迹的打印设置不会恢复。用曲线绘制等任何目标格式都没有的线端标记会成为三角形，报告中会说明。draw.io 将所有渐变绘制为线性渐变；在 Word 中，渐变和旋转的文字留在正文后面的图片中。draw.io 自己导出的带 HTML 标签的 SVG 以 `foreignObject` 保存标签，`reverse` 会将其作为活动内容拒绝。对其他输出格式使用 `--editable` 会报错。

由 docsvg 自身读回时，`samples/source/` 中的每个示例往返回同一格式后，像素差异都在 1.3 % 以内：幻灯片 0.0 %，工作说明书 0.04 %，工作簿 0.2 %，图 1.3 %。图的第 3 页按 SVG 没有记录的文字单元格边框裁切。工作说明书转换为 PowerPoint 时，其 4 个表格成为原生表格，像素差异为 1.4 %，因为表格文字比 Word 绘制的位置低 0.7 pt。把其他示例转换为 Word 和 Excel 时，每个单词也都以相同字号回到原位置，误差在页面的 0.1 % 以内。像素差异在 Word 中不超过 1 %，在 Excel 中最多 2.2 %，主要是因为 Excel 的列和行是整数像素，文字最多移动半个像素。由非工作表页面生成的工作表没有公式和命名样式，其网格按图形确定，而不是原文档中的表格。draw.io 的页面会裁切到图形本身；对齐裁切后，Graphviz、PlantUML 和 BPMN 示例的像素差异在 0.9 % 以内。`tests/reverse_roundtrip.rs` 按格式检查各自的上限。

## 整理、缩小和压缩 SVG {#transform}

```bash
docsvg transform page-0001.svg --output small.svg --minify --precision 2 --remove-metadata
docsvg transform logo.svg --output logo-dark.svg --monochrome "#e5e7eb"
docsvg transform chart.svg --output chart-fluid.svg --responsive
docsvg transform page-0001.svg --output page-0001.svgz      # gzip it
docsvg transform page-0001.svgz --output page-0001.svg      # and back
cat input.svg | docsvg transform - --output - --minify > out.svg
```

> [!NOTE]
> 除输出名称外不带任何选项时，`transform` 只在 SVG 和 SVGZ 之间转换，SVG 本身逐字节保持不变。

`docsvg` 写出的页面本身已经很紧凑，所以 `--minify` 主要去掉的是缩进。路径数据用绘制相同图形的最短命令写出：相对或绝对坐标取较短者，水平和垂直线写成 `H` 和 `V`，不重复相同的命令字母。`stroke-width="1"`、`fill-opacity="1"` 这类默认值属性以及不起作用的 transform 不会写出。一段文字的字形位置合并为一个 `x` 列表。渲染结果相同，文字仍可选中，id、`data-*` 属性、图层和嵌入的 draw.io 源都会保留。`transform` 不会对其他程序生成的 SVG 采用这种写法：其路径数据只会因 `--precision` 和 `--clean-paths` 而改变。中间没有其他内容时，裁剪直接放在被裁剪的元素上；PDF 路径的上下翻转写进坐标本身，而不是在每条路径上写 `matrix(1 0 0 -1 …)`。同一页上出现不止一次的图片（例如图中重复的图标）只在 `<defs>` 中写一次，每个副本是带有自己 id 和 `data-*` 属性的 `<use>`。页面上大多数文字使用的字体族和字号只在根 `<svg>` 上写一次，`xml:space="preserve"` 只加在不加就会改变空格的文字上。

`--style-classes` 更进一步：每组重复出现的 `fill`、`stroke` 和字体属性合并为一条 `<style>` 规则，元素改用 `class`。

```bash
docsvg transform sheet.svg --output sheet-small.svg --style-classes
```

渲染结果相同。适合在未压缩大小重要的场合使用，例如放进提示词的 SVG 或不经 gzip 提供的文件：工作表和图大约缩小五分之一。gzip 之后只对大而重复的页面有帮助（一万行的工作表或密集的图约 6 %）；小页面上 gzip 本来就能找到重复，样式表反而让文件略大。默认关闭。读取 `fill="…"` 属性而不读取 CSS 的工具（包括 `docsvg reverse` 的普通读取）会丢失这些样式。已经带有 `<style>` 元素、`class` 属性或动画的 SVG 保持不变。

## 把转换结果保存到资料库 {#library}

`docsvg library add report.pdf` 会转换到个人资料库而不是你指定的文件夹；用相同选项再次转换同一文件时会复用该结果。之后可用 `docsvg library list`、`find` 和 `path` 查找条目及其页面。参见[保存并查找转换结果](library.md)。

## 为 AI 准备页面 {#ai}

| 命令 | 作用 |
|---|---|
| `docsvg prompt FILE [--mode text\|both\|svg\|outline] [--pages 1,3-5] [--max-tokens N] [--format xml\|markdown\|json] [--keep-audio]` | 把页面写成可放进提示词的形式：按阅读顺序的带位置文本、压缩的 SVG，或两者兼有，限制在估算的令牌预算内。用代码表达动作或声音的文件会多一行 media，除非加 `--keep-audio`，否则省略音频系数。`--mode outline` 不发送绘图，而发送文字和带 id 的部件及其框。 |
| `docsvg check FILE.svg [--png FILE.png] [--json] [--reference IMAGE] [--before SVG] [--at SECONDS]` | 检查人或模型写出的 SVG：标记、脚本和外部引用、页面外的图形、溢出框或互相重叠的文字。有发现时退出状态为 1。还会说明 SVG 用代码表达的动作时长和声音数量，检查音频窗口，把这类文件画成 `--at 秒数`（默认为开头）时的样子，解码声音以找出没有声音的字幕，并报告嵌入媒体、与声称类型不符的图像和 DOCTYPE 实体。`--reference 图片 [--diff 文件]` 与图片比较打分（像素、结构、轮廓、令牌数）；`--before SVG [--allow ID]` 按 id 列出编辑改动，并报告 `--allow` 之外的改动；`--protect [--approve X,Y,W,H]` 绘制两者，并统计已批准矩形之外改变的像素。 |
| `docsvg media FILE.svg [--wav FILE.wav] [--no-background] [--frames DIR] [--at 秒,秒…\|--every 秒] [--json]` | 不运行脚本地回放用代码表达动作和声音的 SVG（Qwen-SVG 风格）：字幕及其秒数、能听到声音的时间段、解码后的 WAV 声音，以及指定秒数的 PNG 帧。见[代码即媒体](ai.md#media-playback)。 |
| `docsvg motion validate\|frames\|export\|sample\|draft\|schema 素材.svg 动效.json` | 为静态 SVG 添加可编辑的动效：对照素材检查动效文档（列出无法解析的 ID），绘制 PNG 帧，把一个状态导出为动画 SVG 或 Lottie，并报告丢弃的效果。见 [SVG 素材动效](motion.md)。 |
| `docsvg motion read\|findings 素材.svg [动效.json]` | 不编码视频，把会动的 SVG 作为视频读取：`--metadata`，或在 `[--start, --end)` 中每 1/`--fps` 秒按 `--size` 和 `--crop` 绘制的帧、区间声音的 WAV 和 `read.json`；`findings` 把模型带时间的发现保存为标注，版本不同则不应用。见[把 SVG 动效作为视频给模型看](video-read.md)。 |
| `docsvg robotlog topics\|read\|findings\|deviations\|schema 录制.mcap` | 不需要 ROS 即可读取 ROS 2 录制：返回最接近所请求秒数的已录制帧，附上时间差和机器人位置，并把模型带时间的发现变成已标定平面图上的标注；`deviations` 把与图纸的差异放到激光确认的位置。见[把机器人录制放到平面图上](robotlog.md)。 |
| `docsvg spatial map\|verify\|locate\|overlay\|update\|schema` | 把已标定的平面图变成 Nav2 地图，读回并追溯到元素；`update` 根据人接受的差异提出新地图。见[从平面图到机器人地图](spatial.md)和[根据机器人巡检提出地图更新](map-updates.md)。 |
| `docsvg layered validate\|preview\|edit\|extract\|export\|import\|review\|evaluate\|schema 文档.json` | 由一张图片生成的分层素材：检查图层文档，与源图片并排显示，移动、隐藏、换色、改字，单独取出一个部件，导出 SVG、PNG 或 Office 并报告哪些图层仍是图片。见[由图片生成分层素材](layered.md)。 |
| `docsvg simtest bind\|check\|run\|evaluate\|adapters\|schema 契约.json` | 由图纸生成的仿真测试：把区域、禁入区、目标和路径连同图纸版本绑定到 SVG 元素，在运行前拒绝单位、坐标系、标定不一致、过期图纸和不支持的输入（退出码 3），用内置的伪运动学适配器运行或判定已记录的轨迹，并把结果叠加到图纸上。见[由图纸生成仿真测试](simtest.md)。 |
| `docsvg counterexample check\|generate\|replay\|schema 规格.json` | 由图纸生成反例：改变 simtest 场景的货架间距、物体位置、起点、传感器缺失、噪声、延迟和速度，在生成前拒绝单位、坐标系、标定和版本不一致、缺失的资源和不支持的物理属性（退出码 3），在内置伪适配器上运行每个有效用例，统计 pass、fail、invalid、excluded 和 incomplete，把每个失败缩小到边界，并写出带 SVG 叠加图的数据集；`replay` 重新判定记录的轨迹。参见[由图纸生成反例](counterexample.md)。 |
| `docsvg failure context\|test\|differences\|schema 规格.json` | 针对录制的运行为何失败，逐一改变反例规格中的一个变量来试验模型的假设，分为已复现、未复现、无法表达和未能试验，从不断言原因；已复现的会与同一秒的录制帧并排。规格或回答被拒绝时退出码为 3：见[试验失败假设](failure-hypotheses.md) |
| `docsvg demonstration context\|draft\|schema 设置.json` | 用模型从人的示范录像中读出的步骤起草作业卡和动作草图：每处引用都在文档中重新查找，超出上限或触及禁入区域的步骤附原因排除，无法核实的步骤由安全保持拦住。人批准之前不会执行。设置或回答被拒绝时退出码为 3：见[从示范起草作业卡](demonstrations.md) |
| `docsvg scout list\|run\|context\|draft\|schema 清单.json` | 在以 URL、SHA-256 和许可证列出的公开文件中寻找转换缺陷：每个文件在单独进程中于上限内转换，记录崩溃、超时、大量警告、文字缺失和空白页；模型的 Issue 草稿只有在其编造的小文件出现相同症状时才保留。不下载，也不提交。有剩余时退出码为 1，输入被拒绝时为 3：见[用公开文件寻找转换缺陷](scout.md) |
| `docsvg motion fit context\|round\|schema 素材 [动效]` | 用模型提出的关键帧让动效贴近参考视频：按视频各帧的秒数绘制 SVG，以画面或元素位置测量差异，并交回差异最大的秒数，直到误差达标或不再改善。只有达标时退出码为 0：见[让动效贴近参考视频](motion-fit.md) |
| `docsvg labelled scenes\|prepare\|collect\|agreement\|schema` | 从图纸制作供机器人识别用的带标签图像：为你自己的图像模型输出每次只改一处的场景及其掩码，生成交给检查者的说明，只把合格的图像收入数据集，并给出模型与人的检查一致率：见[从图纸制作机器人用的带标签图像](labelled-images.md) |
| `docsvg redraw lines\|context\|judge\|schema` | 只重画绘图机漏掉的线：从分层图像中取出线条图层，把成品照片叠放到作业计划上，用照片像素核对模型的说法，并写出供 `docsvg work gcode` 只重画属实部分的记录。没有要重画的线时退出码为 1：见[只重画漏掉的线](redraw.md) |
| `docsvg trace index\|query\|overlay\|import\|adapters\|schema 会话.json` | 图纸元素与固件跟踪：把一次运行的 SVG 元素、动作日志和指令跟踪联系起来（先按作业 ID 精确匹配，再按有界时间窗口；不确定的不做选择），拒绝其他运行、图纸版本、标定或构建（退出码 3），回答元素、作业、时间、地址、函数和行的查询，并把活动叠加到图纸上。参见[图纸元素与固件跟踪](firmware-trace.md)。 |
| `docsvg kernel-eval kernels\|run\|import\|compare\|table\|schema` | kernel 的质量与成本：在 SVG 用例上按参数扫描运行几何 kernel（曲线分段、简化、路径压缩、渲染），以物理单位与独立参考比较，统计成本（抽象指令、点、字节、像素），写出 `report.json` 和 `pareto.svg`，导入外部测量 trace，并以质量优先比较候选 kernel 与基准；拒绝时退出码为 3。参见[kernel 的质量与成本](kernel-eval.md) |
| `docsvg sketch validate\|render\|import\|patch\|project\|resolve\|encode\|decode\|replay\|metrics\|profile\|schema 草图.json` | 面向机器人策略的动作草图：一个观测上的框、点、箭头、路径和旋转提示，带 ID、版本和来源；带代码校验，绘制编辑用叠加图和策略用图片，把手工修改的 SVG 读回为补丁，补丁只应用于其版本，把坐标投影到视图、设备或页面，通过提供的标定逐个位置带状态解析，针对录制的响应编码和解码 Action-Sketcher 回答格式，并重放录制。不使用模型或机器人。参见[面向机器人策略的动作草图](action-sketches.md)。 |
| `docsvg workspace init\|apply\|query\|render\|replay\|fork\|run\|schema` | 用于推理的可视化工作区：在 revision 上执行带类型的几何操作（基于旧 revision 的调用会冲突，退出码 3），附 exactness 测量重叠、边距、距离和角度，绘制裁剪后的 SVG 或 PNG，并重放日志。见[可视化工作区](workspace.md)。 |
| `docsvg condition export FILE.svg --output DIR [--select IDS] [--region NAME=X,Y,W,H] [--protect IDS] [--size WxH]` 和 `docsvg condition composite IMAGE --conditions DIR --output FILE.png [--fit contain\|cover\|stretch]` | 把 SVG 版式绘制成供图像生成模型使用的轮廓、蒙版和 ID 蒙版图像，并把受保护的文字和标志放回生成结果上。参见[把版式用作图像生成的条件](conditions.md)。 |
| `docsvg mcp [--root DIR] [--library DIR]` | 通过 MCP 向 AI 代理提供转换、阅读、检查、绘制和库搜索 |
| `docsvg mcp --transport http`, `--transport responses` | 可选：在 `127.0.0.1` 上以 Streamable HTTP（需要 Bearer 令牌）提供同样的工具，或作为调用 OpenAI Responses API 的应用的函数工具提供；参见 [Responses API](responses-api.md) |

示例见[用于 AI 提示词的 SVG](ai.md)，连接代理的方法见[安装](installation.md#mcp)。

## 在其他工具中使用 {#integrations}

| 工具 | 方法 |
|---|---|
| Makefile | `preview/%: documents/%.pdf ; docsvg $< --output $@` |
| GitHub Actions | `uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main`，参见 [CI 与 GitHub Actions](ci.md) |
| GitHub CLI | 运行 `./scripts/install-gh-extension.sh` 后，使用 `gh docsvg convert report.pdf --output preview/report` |
| AI 助手 | Claude Code 和 Codex 插件会替你调用 `docsvg`，`docsvg mcp` 则把它提供给任何 MCP 客户端，参见[用于 AI 提示词的 SVG](ai.md) |

## 常见错误 {#errors}

| `Caused by:` 行的开头 | 原因与解决方法 |
|---|---|
| `invalid input: output directory must be empty` | 该文件夹中已有文件。使用新文件夹，或清空这个文件夹。 |
| `unsupported input` | 无法识别该格式。检查扩展名，或运行 `docsvg formats <extension>`。 |
| `safety limit exceeded` | 文件超过了某个上限。消息会指出是哪个上限；只有在信任该文件时才调高它。 |
| `I/O error` | 输入不存在，或无法写入该文件夹。 |

## 注意事项 {#pitfalls}

> [!WARNING]
> **输出文件夹必须是新的或空的。** docsvg 从不覆盖或删除文件：如果文件夹中有任何内容，命令会在写入之前停止，并显示 `invalid input: output directory must be empty`。

> [!WARNING]
> **每次运行只有一个输入。** 要转换多个文件，请循环处理，每个文件使用一个输出文件夹，如[转换大量文件](#batch)所示。

> [!WARNING]
> **调高安全上限不是解决办法。** `--max-input-mib`、`--max-entry-mib` 和 `--max-xml-events` 用于拦下超大或恶意的文件。对不可信的上传文件请调低它们，只有对你信任的文件才调高其中某一项。

> [!WARNING]
> **`--outline-embedded-pdf-text` 会把文本变成形状。** PDF 的页面看起来完全一致，Word 文件中使用嵌入字体的文字也保持原来的字形，但这些文本无法再被选中。请确认字体许可允许这样做。

> [!WARNING]
> **`reverse` 不会重建 Office 文档。** 在 PowerPoint、Word 和 Excel 输出中，每一页都是一张矢量图片；原来的版式、段落和公式不会被重建。参见[把 SVG 写回其他格式](#reverse)。

## 相关页面 {#related}

- [参考：命令行](https://ryusui-hiro.github.io/document-svg/reference.html#cli): 每个选项及其默认值。
- [阅读转换报告](reports.md): `conversion.json` 和 `--json` 包含什么。
- [CI 与 GitHub Actions](ci.md): 在工作流中运行 docsvg，并预览改动的文档。
- [图像转 SVG](images.md): 用于图片和扫描件的描摹选项。
