# 图表

图表文件转换效果很好：形状保持其几何形状，标签保持为文本，而且有几种格式可以转回可编辑的图表。

图表的底层是文本或 XML。本指南介绍 draw.io、BPMN 以及基于文本的图表语言。

![示例 draw.io 流程图，已转换为 SVG](https://ryusui-hiro.github.io/document-svg/assets/samples/drawio/page-0001.svg)

## 开始之前 {#before}

- 已安装 docsvg 或其中一个包。参见[安装](installation.md)。
- 要绘制来自形状库的 draw.io 形状，需要该库的模板 XML，且该库须是你有权使用的。
- 运行示例需要仓库的检出目录，其中包含 `samples/source/` 中的文件。

## 快速示例 {#quick}

```bash
docsvg samples/source/sample.drawio --output out/flow
docsvg samples/source/sample.bpmn --output out/process
```

图表的每一页都会成为输出文件夹中的 `page-NNNN.svg`，旁边还有 `conversion.json`。

## 支持的图表格式 {#formats}

| 格式 | 扩展名 | 绘制内容 | 从 SVG 转回 |
|---|---|---|---|
| draw.io / diagrams.net | `.drawio`、`.dio`、`.xml` | 文件的每一页、形状、连接线、标签、形状库 | `.drawio`，嵌入了源数据时可编辑 |
| BPMN 2.0 | `.bpmn` | 事件、活动、网关、泳道、数据、注释和各种流，位于图表坐标处 | 否 |
| CMMN、DMN | `.cmmn`、`.dmn` | 案例计划；决策表绘制为表格 | 否 |
| Graphviz | `.dot`、`.gv` | 按层次布局的图 | `.dot` |
| Mermaid | `.mmd` | 流程图、时序图、类图、状态图、ER 图、饼图 | `.mmd` |
| PlantUML | `.puml` | 时序图和类图 | 否 |
| D2、Excalidraw | `.d2`、`.excalidraw` | 形状和连接 | 否 |
| Visio | `.vsdx`、`.vdx` | 来自主控形状的形状、组合、曲线、带箭头的连接线、文本 | 否 |
| Visio 二进制 | `.vsd` | 仅文件头部信息 | 否 |
| 图文件 | `.graphml`、`.gexf`、`.gml` | 节点和边 | 否 |

## draw.io {#drawio}

包含多页的 `.drawio` 文件会为每页生成一个 SVG（`page-0001.svg`、`page-0002.svg`……）。每页的名称保存在 SVG 的 `<title>` 中。

```bash
docsvg architecture.drawio --output out/architecture
```

### 形状库 {#stencils}

来自形状库的形状（AWS、Azure、网络图标、你公司自己的形状）定义在图表之外。传入该库的模板 XML，这些形状就会被绘制；没有它时，每个这样的形状都会变成带标签的占位方框，报告会指出它来自哪个库：

```text
drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; pass that library's stencil file to draw it, or a placeholder rectangle with its label is used instead
```

```bash
docsvg samples/source/sample.drawio --output out/flow --stencils samples/source/sample-stencils.xml
```

`--stencils` 接受一个文件或文件夹，并且可以重复指定。本仓库不附带厂商图标库；请使用你有权使用的图标库。

### 往返转回 draw.io {#roundtrip}

使用 `--embed-drawio-source` 时，每个 SVG 都带有其所在页面的图表副本。该 SVG 仍然像普通图像一样显示，而 draw.io（或 `docsvg reverse`）可以再次把它打开为可编辑的形状：

```bash
docsvg samples/source/sample.drawio --output out/flow --embed-drawio-source
docsvg reverse out/flow --output flow-again.drawio
```

`reverse` 会报告它做了什么，例如 `3 page(s) were restored from the diagram source the SVG carries; they are editable shapes again`。没有嵌入源数据的 SVG 则会变成图表中的一张图片，报告也会说明这一点。加上 `--editable` 后，这样的页面会根据所画内容重建为 draw.io 形状、标签和连接线；原来的形状类型和样式无从得知，因此之后需要整理（[详情](cli.md#reverse-editable)）。

当图表以 SVG 形式保存在 Git 仓库或 wiki 中时，这很有用：每个人都能看到图像，需要修改的人则在 draw.io 中打开同一个文件。

## BPMN {#bpmn}

BPMN 文件根据其图表交换（BPMN DI）部分绘制：每个形状和路径点都放在建模工具放置的位置。没有 DI 坐标的文件会被拒绝，因为没有可绘制的布局。

```bash
docsvg samples/source/sample.bpmn --output out/process
```

顺序流、池之间的消息流、数据对象、注释，以及说明事件在等待什么的图标都会绘制。文件中没有形状的元素会被省略并给出警告。不绘制任务类型图标和循环标记，流程永远不会被执行。

转换后的 BPMN 图表也很适合作为生成式 AI 模型的示例。参见[少样本示例](ai.md#few-shot)。

## Graphviz、Mermaid 和 PlantUML {#text-diagrams}

这些格式由 docsvg 自己进行布局，因为文件描述的是结构而不是位置：

```bash
docsvg samples/source/sample.dot --output out/graph
docsvg samples/source/sample.mmd --output out/flowchart
docsvg samples/source/sample.puml --output out/sequence
```

布局由 docsvg 自己计算：Mermaid 流程图或 Graphviz 图显示的节点和边与官方工具相同，但位置不一定相同。Mermaid 流程图、时序图和饼图会按各自的类型绘制。类图、状态图和 ER 图绘制为方框和箭头：类成员和实体属性会被省略，所有关系都画成普通箭头，并把标签或基数写在箭头上，省略的内容会在报告中给出警告。会读取 YAML 前置元数据（`---` … `---`），其中的 `title` 用作页面标题。其他类型（例如 `gantt`、`mindmap`、`gitGraph`）会报错并指出类型名称，而不是生成错误的图片。

`reverse` 可以从 SVG 写出 `.dot` 和 `.mmd`。docsvg 从 `.dot` 或 `.mmd` 文件写出的 SVG 会根据其元数据精确还原。其他 SVG 则通过查找方框、标签和线条来启发式地读取。

## Visio {#visio}

`.vsdx` 图纸按页从 ShapeSheet 读取：

- **主控形状和样式**：从模具放置的形状，凡是自身没有设置的单元格、几何和文本，都从主控形状继承，与 Visio 的行为一致。仍未设置的线条、填充和文本设置来自形状的样式表。主控形状不在文件中的形状只按自身的单元格绘制，报告会写出该形状的名称。
- **组合**：成员形状绘制在组合内，随组合一起移动和旋转。
- **带比例的图纸**：设置了绘图比例的页面（例如 1/4 英寸 = 1 英尺的平面图）按纸张尺寸绘制，线宽、箭头和文字保持在纸面上的大小。
- **曲线**：圆弧、椭圆弧和椭圆保持精确形状。NURBS 曲线、样条和折线通过密集采样的点绘制。
- **连接线**：有走线的连接线沿走线绘制，两端带箭头。开放箭头和常见的实心三角箭头按原样绘制；其他箭头样式画成实心三角，并给出警告。

- **线条和文本**：绘制虚线和点线线型、线端形状、圆角以及线条和填充的透明度。文本保留字体、字号、颜色、粗体和斜体，文本中途更换格式的地方也照样绘制。每个段落按设置左对齐、居中或右对齐，并保留缩进、行距、段前段后间距和项目符号，竖排文本（`TextDirection`）按从右到左的列自上而下阅读，汉字和假名直立，标点和括号使用竖排字形，拉丁文字横倒排列；中日文在字符之间换行，但不会让行首出现句末标点、右括号，也不会让行末出现左括号。文本按设置位于文本块的顶部、中部或底部，按文本块自身的角度旋转；设置了文本背景色时绘制在背景色之上。连接线的标签放在文件指定的文本位置，未指定时放在连接线中间。
- **图层**：所属图层全部隐藏的形状不绘制，与 Visio 相同；至少属于一个可见图层或不属于任何图层的形状会绘制。不使用图层的打印设置。
- **背景页**：页面的背景页以及该背景页自身的背景，按由远及近的顺序绘制在页面后方。背景页本身不单独输出为页面。
- **渐变和阴影**：线性和径向渐变按其色标绘制，并按设置随形状旋转或在页面上保持方向。矩形和路径渐变绘制为从同一点出发的径向渐变。阴影以其颜色和透明度绘制在形状下方，偏移量取页面或形状自身的设置；带模糊的阴影会模糊绘制，发光绘制在形状周围。斜向阴影和图案阴影绘制为简单的偏移阴影。旧图纸的填充图案也会绘制：图案 2–24 绘制为线条网纹，25–40 绘制为背景色到前景色的渐变，与 LibreOffice 的绘制方式相同。
- **图片**：PNG、JPEG、GIF、BMP 和 WebP 图片绘制在形状所放置的位置。EMF 和 WMF 图片也与 PowerPoint 文件一样转换为 SVG 后绘制。Excel 表格等嵌入对象按其保存的预览图片绘制，这也是 Visio 在打开对象之前显示的内容；对象本身不会被读取或运行。没有预览的对象以及无法转换的图元文件不绘制，报告会写出包含它们的每个形状。

不绘制的内容：棱台、映像、柔化边缘等主题效果。它们不给出警告直接省略。网纹以等距线条绘制，与 Visio 的像素图案在细节上有所不同。Visio 2003–2010 的 XML 图纸（`.vdx`）按同样方式读取，包括主控形状、样式表和文档的颜色表。二进制 `.vsd` 文件只显示其头部信息的预览；如需完整查看，请另存为 `.vsdx`。宏永远不会被运行。

## 文档中的图表 {#docs}

图表与 docsvg 结合使用的几种方式：

- **保留源文件，发布 SVG。** 在 CI 中转换 `.drawio` 或 `.bpmn` 文件，然后提交或部署 SVG；[CI 与 GitHub Actions](ci.md#sync) 中有一个让二者保持同步的工作流。
- **让它们更小。** `docsvg transform page-0001.svg --output diagram.svg --minify --precision 1 --remove-metadata` 把 BPMN 示例从 7 KB 缩小到 4 KB。先用 `--no-metadata` 转换还能再省一点。
- **让它们可以随主题变化。** `--monochrome currentColor` 和 `--responsive` 会生成类似图标的 SVG，跟随页面的文字颜色和宽度。

## 注意事项 {#pitfalls}

> [!WARNING]
> **库形状需要它的库。** 没有 `--stencils` 时，来自形状库的 draw.io 形状会绘制为带标签的占位方框。参见[形状库](#stencils)。

> [!WARNING]
> **BPMN 需要图表坐标。** 没有 BPMN DI 部分的 BPMN 文件会被拒绝，因为没有可绘制的布局。

> [!WARNING]
> **有些 Mermaid 图表不会按其类型绘制。** 只有流程图和时序图会。其他类型（例如 `pie`）不会给出警告，因此请用肉眼检查这些结果。

> [!WARNING]
> **文本图表使用 docsvg 自己的布局。** Graphviz、Mermaid 和 PlantUML 显示的节点和边与官方工具相同，但位置不一定相同。

> [!WARNING]
> **只有带源数据的 SVG 才能再次变得可编辑。** `reverse … .drawio` 只会从用 `--embed-drawio-source` 生成的 SVG 恢复形状；其他任何 SVG 都会变成一张图片。

## 相关页面 {#related}

- [CI 与 GitHub Actions](ci.md#sync): 在 CI 中重新绘制图表，并在某个图表过时时失败。
- [用于 AI 提示词的 SVG](ai.md#few-shot): 把转换后的 BPMN 图表用作少样本示例。
- [命令行](cli.md#reverse): 把 SVG 写回 draw.io、Graphviz 和其他格式。
- [支持的格式](https://ryusui-hiro.github.io/document-svg/formats.html): 每种图表格式及其评级。
